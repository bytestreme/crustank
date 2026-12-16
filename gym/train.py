import argparse
import csv
import time
from pathlib import Path

import crustank
import torch

from arena_env import ArenaEnv, Crowd
from ppo import Batch, Net, Settings, advantages, chance_of, sample, update
from rivals import Rivals

NETS = Path(__file__).parent / "nets"
STEPS = 128
REPORT_EVERY = 10
CHECKPOINTS = 10
EARLY = (0.5, 1, 2)
SLOTS = 6
SCRIPTED = ("still", "wanderer", "hunter")
CROWDS = [
    Crowd(32, 32, {"learner": 1, "still": 1}),
    Crowd(16, 32, {"learner": 1, "wanderer": 1}),
    Crowd(48, 32, {"learner": 1, "hunter": 1}),
    Crowd(48, 32, {"learner": 1, "past": 1}),
    Crowd(24, 48, {"learner": 4, "past": 2, "hunter": 2}),
    Crowd(24, 64, {"learner": 8, "past": 4, "hunter": 4}),
]


def fresh():
    return Net(crustank.OBSERVATION, crustank.ACTIONS)


def save(net, name):
    path = NETS / f"{name}.pt"
    path.parent.mkdir(parents=True, exist_ok=True)
    torch.save(net.state_dict(), path)


def load(name):
    net = fresh()
    net.load_state_dict(torch.load(NETS / f"{name}.pt", weights_only=True))
    return net


class Collector:
    def __init__(self, env):
        self.env = env
        self.names = [str(crowd) for crowd in env.crowds]
        self.kinds = torch.from_numpy(env.kinds)
        self.fights = torch.zeros(2, len(env.crowds))
        env.reset()

    @torch.no_grad()
    def collect(self, net, settings):
        shape = (STEPS, self.env.num_envs)
        seen = torch.zeros(*shape, crustank.OBSERVATION)
        actions = torch.zeros(shape, dtype=torch.int64)
        chances = torch.zeros(shape)
        values = torch.zeros(shape)
        rewards = torch.zeros(shape)
        alive = torch.zeros(shape, dtype=torch.bool)
        died = torch.zeros(shape, dtype=torch.bool)
        steered = torch.zeros(shape, dtype=torch.bool)

        current = torch.from_numpy(self.env.refresh())
        for step in range(STEPS):
            all_chances, values[step] = net(current)
            seen[step] = current
            actions[step] = sample(all_chances)
            chances[step] = chance_of(all_chances, actions[step])

            after, reward, ended, _, info = self.env.step(actions[step].numpy())
            rewards[step] = torch.from_numpy(reward)
            died[step] = torch.from_numpy(ended)
            alive[step] = torch.from_numpy(info["alive"])
            steered[step] = torch.from_numpy(info["steered"])
            kills = torch.from_numpy(info["kills"]).float()
            self.fights[0].index_add_(0, self.kinds, kills)
            self.fights[1].index_add_(0, self.kinds, died[step].float())
            current = torch.from_numpy(after)

        over = died | ~alive
        gain = advantages(
            rewards,
            values,
            torch.cat([values[1:], net(current)[1].unsqueeze(0)]),
            over,
            over,
            settings.discount,
            settings.smoothing,
        )
        return Batch(
            seen=seen[alive],
            actions=actions[alive],
            chances=chances[alive],
            advantages=gain[alive],
            returns=(gain + values)[alive],
            steered=steered[alive],
        )

    def ratios(self):
        kills, deaths = self.fights
        ratios = kills / deaths.clamp(min=1)
        self.fights = torch.zeros_like(self.fights)
        return dict(zip(self.names, ratios.tolist()))


def train(net, name, millions, rate, death, seed):
    torch.manual_seed(seed)
    settings = Settings(discount=crustank.DISCOUNT)
    rivals = Rivals(SLOTS)
    rivals.add(net)
    env = ArenaEnv(CROWDS, seed, rivals, death)
    collector = Collector(env)
    optimizer = torch.optim.Adam(net.parameters(), lr=rate, eps=1e-5)
    each = env.num_envs * STEPS
    rounds = max(1, round(millions * 1e6 / each))
    checkpoint = max(1, rounds // CHECKPOINTS)
    early = {max(1, round(million * 1e6 / each)) for million in EARLY}
    save(net, f"{name}/{0:05.1f}")

    with open(NETS / f"{name}.csv", "w", newline="") as file:
        log = None
        started = time.perf_counter()
        for round_number in range(1, rounds + 1):
            for group in optimizer.param_groups:
                group["lr"] = rate * (1 - (round_number - 1) / rounds)
            rivals.draw()
            report = update(net, optimizer, collector.collect(net, settings), settings)
            decisions = round_number * each
            if round_number % checkpoint == 0 or round_number in early:
                save(net, f"{name}/{decisions / 1e6:05.1f}")
            if round_number % REPORT_EVERY and round_number != rounds:
                continue

            rivals.add(net)
            speed = decisions / (time.perf_counter() - started)
            ratios = collector.ratios()
            row = {"decisions": decisions, **ratios, **report}
            if log is None:
                log = csv.DictWriter(file, row)
                log.writeheader()
            log.writerow(row)
            file.flush()
            save(net, name)
            shown = "  ".join(f"{ratio:6.2f}" for ratio in ratios.values())
            print(
                f"{decisions / 1e6:6.1f}M  {shown}  entropy {row['entropy']:.2f}  "
                f"moved {row['moved']:.4f}  {speed:8,.0f}/s",
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("name", help="net to save")
    parser.add_argument("--start", help="net to continue from")
    parser.add_argument("--millions", type=float, default=5)
    parser.add_argument("--rate", type=float, default=3e-4)
    parser.add_argument("--death", type=float, default=1.0, help="price of own death")
    parser.add_argument("--seed", type=int, default=1)
    options = parser.parse_args()
    if options.name in SCRIPTED:
        parser.error(f"{options.name} is the name of a scripted bot")

    torch.manual_seed(options.seed)
    net = load(options.start) if options.start else fresh()
    print("kills per death in: " + ", ".join(map(str, CROWDS)))
    train(
        net,
        options.name,
        options.millions,
        options.rate,
        options.death,
        options.seed,
    )

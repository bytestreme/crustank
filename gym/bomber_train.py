import argparse
import csv
import time

import crustank
import torch

from arena_env import Crowd
from bomber_env import BomberEnv
from bomber_net import NETS, BomberNet, load, save
from ppo import Batch, Settings, advantages, chance_of, sample, update
from rivals import Rivals

STEPS = 64
REPORT_EVERY = 5
CHECKPOINTS = 10
SLOTS = 4
CROWDS = [
    Crowd(160, 32, {"learner": 1, "planner": 1}),
    Crowd(96, 32, {"learner": 1, "past": 1}),
    Crowd(48, 48, {"learner": 4, "planner": 4}),
    Crowd(32, 64, {"learner": 6, "planner": 4, "past": 2}),
    Crowd(64, 32, {"learner": 1, "still": 1}),
]


class Collector:
    def __init__(self, env, device):
        self.env = env
        self.device = device
        self.names = [str(crowd) for crowd in env.crowds]
        self.kinds = torch.from_numpy(env.kinds)
        self.fights = torch.zeros(2, len(env.crowds))

    @torch.no_grad()
    def collect(self, net, settings):
        shape = (STEPS, self.env.num_envs)
        seen = torch.zeros(*shape, crustank.OUTLOOK, device=self.device)
        actions = torch.zeros(shape, dtype=torch.int64)
        chances, values, rewards = (torch.zeros(shape) for _ in range(3))
        alive, died, steered = (torch.zeros(shape, dtype=torch.bool) for _ in range(3))

        current = torch.from_numpy(self.env.refresh()).to(self.device)
        for step in range(STEPS):
            all_chances, value = net(current)
            chosen = sample(all_chances)
            seen[step] = current
            values[step] = value.cpu()
            actions[step] = chosen.cpu()
            chances[step] = chance_of(all_chances, chosen).cpu()

            after, reward, ended, info = self.env.step(actions[step].numpy())
            rewards[step] = torch.from_numpy(reward)
            died[step] = torch.from_numpy(ended)
            alive[step] = torch.from_numpy(info["alive"])
            steered[step] = torch.from_numpy(info["steered"])
            kills = torch.from_numpy(info["kills"]).float()
            self.fights[0].index_add_(0, self.kinds, kills)
            self.fights[1].index_add_(0, self.kinds, died[step].float())
            current = torch.from_numpy(after).to(self.device)

        over = died | ~alive
        following = torch.cat([values[1:], net(current)[1].cpu().unsqueeze(0)])
        gain = advantages(
            rewards,
            values,
            following,
            over,
            over,
            settings.discount,
            settings.smoothing,
        )
        return Batch(
            seen=seen[alive.to(self.device)],
            actions=actions[alive].to(self.device),
            chances=chances[alive].to(self.device),
            advantages=gain[alive].to(self.device),
            returns=(gain + values)[alive].to(self.device),
            steered=steered[alive].to(self.device),
        )

    def ratios(self):
        kills, deaths = self.fights
        ratios = kills / deaths.clamp(min=1)
        self.fights = torch.zeros_like(self.fights)
        return dict(zip(self.names, ratios.tolist()))


def train(net, name, millions, rate, death, settings, seed, device):
    net = net.to(device)
    rivals = Rivals(SLOTS, device)
    rivals.add(net)
    env = BomberEnv(CROWDS, seed, rivals, death)
    collector = Collector(env, device)
    optimizer = torch.optim.Adam(net.parameters(), lr=rate, eps=1e-5)
    each = env.num_envs * STEPS
    rounds = max(1, round(millions * 1e6 / each))
    checkpoint = max(1, rounds // CHECKPOINTS)
    save(net, f"{name}/{0:05.1f}")

    with open(NETS / f"{name}.csv", "w", newline="") as file:
        log = None
        started = time.perf_counter()
        for number in range(1, rounds + 1):
            for group in optimizer.param_groups:
                group["lr"] = rate * (1 - (number - 1) / rounds)
            rivals.draw()
            report = update(net, optimizer, collector.collect(net, settings), settings)
            decisions = number * each
            if number % checkpoint == 0:
                save(net, f"{name}/{decisions / 1e6:05.1f}")
                rivals.add(net)
            if number % REPORT_EVERY and number != rounds:
                continue

            speed = decisions / (time.perf_counter() - started)
            ratios = collector.ratios()
            row = {"decisions": decisions, **ratios, **report}
            if log is None:
                log = csv.DictWriter(file, row)
                log.writeheader()
            log.writerow(row)
            file.flush()
            save(net, name)
            shown = "  ".join(f"{ratio:5.2f}" for ratio in ratios.values())
            print(
                f"{decisions / 1e6:5.1f}M  {shown}  entropy {row['entropy']:.2f}  "
                f"value {row['value_loss']:.3f}  moved {row['moved']:.4f}  {speed:,.0f}/s",
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("name", help="net to save")
    parser.add_argument("--start", help="net to continue from")
    parser.add_argument("--millions", type=float, default=10)
    parser.add_argument("--rate", type=float, default=2e-4)
    parser.add_argument("--death", type=float, default=1.0, help="price of own death")
    parser.add_argument("--curiosity", type=float, default=0.01)
    parser.add_argument("--discount", type=float, default=0.99)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--device", default="mps" if torch.backends.mps.is_available() else "cpu")
    options = parser.parse_args()
    torch.manual_seed(options.seed)
    net = load(options.start) if options.start else BomberNet()
    settings = Settings(
        discount=options.discount,
        curiosity=options.curiosity,
        epochs=3,
        minibatch=4096,
        clip=0.15,
    )
    print("kills per death in: " + ", ".join(map(str, CROWDS)))
    train(
        net,
        options.name,
        options.millions,
        options.rate,
        options.death,
        settings,
        options.seed,
        options.device,
    )

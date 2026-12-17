import argparse
import time

import crustank
import numpy as np
import torch

from arena_env import Crowd
from bomber_env import BomberEnv
from bomber_net import BomberNet, save
from ppo import advantages, chance_of, sample

STEPS = 32
EPOCHS = 2
MINIBATCH = 2048
DISCOUNT = 0.99
SMOOTHING = 0.95
REPORT_EVERY = 10
CROWDS = [
    Crowd(192, 32, {"learner": 1, "planner": 1}),
    Crowd(64, 32, {"learner": 2, "planner": 2}),
    Crowd(64, 48, {"learner": 4, "planner": 4}),
    Crowd(32, 64, {"learner": 6, "planner": 6}),
    Crowd(64, 48, {"learner": 1, "still": 1}),
]


def imitate(name, millions, rate, seed, device):
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    env = BomberEnv(CROWDS, seed)
    net = BomberNet().to(device)
    optimizer = torch.optim.Adam(net.parameters(), lr=rate)
    each = env.num_envs * STEPS
    rounds = round(millions * 1e6 / each)
    started = time.perf_counter()
    told = {"agreed": 0.0, "count": 0, "kills": 0, "deaths": 0}

    for number in range(1, rounds + 1):
        trust = min(1.0, 2 * number / rounds)
        for group in optimizer.param_groups:
            group["lr"] = rate * (1 - 0.9 * number / rounds)
        shape = (STEPS, env.num_envs)
        seen = torch.zeros(*shape, crustank.OUTLOOK, device=device)
        labels = torch.zeros(shape, dtype=torch.int64)
        known = torch.zeros(shape, dtype=torch.bool)
        rewards, values = torch.zeros(shape), torch.zeros(shape)
        over = torch.zeros(shape, dtype=torch.bool)
        counted = torch.zeros(shape, dtype=torch.bool)

        current = torch.from_numpy(env.refresh()).to(device)
        for step in range(STEPS):
            with torch.no_grad():
                chances, value = net(current)
            own = sample(chances).cpu().numpy()
            advice = env.advice()
            has_advice = advice != crustank.NO_ADVICE
            follows = has_advice & (rng.random(env.num_envs) >= trust)
            seen[step], values[step] = current, value.cpu()
            labels[step] = torch.from_numpy(np.where(has_advice, advice, 0).astype(np.int64))
            known[step] = torch.from_numpy(has_advice)
            after, reward, died, info = env.step(np.where(follows, advice, own))
            rewards[step] = torch.from_numpy(reward)
            alive = torch.from_numpy(info["alive"])
            over[step] = torch.from_numpy(died) | ~alive
            counted[step] = alive
            told["kills"] += int(info["kills"].sum())
            told["deaths"] += int(died.sum())
            current = torch.from_numpy(after).to(device)

        with torch.no_grad():
            last = net(current)[1].cpu()
        following = torch.cat([values[1:], last.unsqueeze(0)])
        gain = advantages(rewards, values, following, over, over, DISCOUNT, SMOOTHING)
        returns = (gain + values)[counted].to(device)
        seen, labels, known = seen[counted.to(device)], labels[counted].to(device), known[counted].to(device)

        for _ in range(EPOCHS):
            for chosen in torch.randperm(len(seen)).to(device).split(MINIBATCH):
                chances, value = net(seen[chosen])
                told_so = chance_of(chances, labels[chosen])
                usable = known[chosen] & (told_so > -1e6)
                copy_loss = -torch.where(usable, told_so, 0.0).sum() / usable.sum().clamp(min=1)
                loss = copy_loss + 0.25 * (value - returns[chosen]).pow(2).mean()
                optimizer.zero_grad()
                loss.backward()
                torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
                optimizer.step()
        agreed = (chances.argmax(-1) == labels[chosen])[usable].float().mean().item()
        told["agreed"] += agreed
        told["count"] += 1

        if number % REPORT_EVERY == 0 or number == rounds:
            decisions = number * each
            speed = decisions / (time.perf_counter() - started)
            print(
                f"{decisions / 1e6:5.1f}M  agrees {told['agreed'] / told['count']:.0%}  "
                f"copy {copy_loss.item():.2f}  kills per death "
                f"{told['kills'] / max(told['deaths'], 1):.2f}  own moves {trust:.0%}  {speed:,.0f}/s",
                flush=True,
            )
            told = {"agreed": 0.0, "count": 0, "kills": 0, "deaths": 0}
            save(net, name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("name", help="net to save")
    parser.add_argument("--millions", type=float, default=4)
    parser.add_argument("--rate", type=float, default=1e-3)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--device", default="mps" if torch.backends.mps.is_available() else "cpu")
    options = parser.parse_args()
    imitate(options.name, options.millions, options.rate, options.seed, options.device)

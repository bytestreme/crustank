import argparse

import crustank
import numpy as np
import torch

from bomber_net import load
from ppo import sample

SECONDS = 120
DECISIONS_PER_SECOND = 30 / crustank.DECISION_TICKS
DUELS = {"size": 32, "each": 1, "arenas": 96}
CROWD = {"size": 96, "each": 12, "arenas": 12}
SCRIPTED = ("planner", "wanderer", "still")


def fight(first, second, size, each, arenas, seconds=SECONDS):
    sides = (first, second)
    roles = [one if isinstance(one, str) else "outside" for one in sides] * each
    world = crustank.BomberArenas([(size, roles)] * arenas, seed=11)
    torch.manual_seed(11)
    driven = [side for side, role in enumerate(roles[:2]) if role == "outside"]

    seen = world.observations()
    actions = np.zeros(len(seen), dtype=np.uint8)
    for _ in range(round(seconds * DECISIONS_PER_SECOND)):
        for place, side in enumerate(driven):
            seats = slice(place, None, len(driven))
            actions[seats] = sides[side](torch.from_numpy(seen[seats]))
        seen = world.step(actions)[0]

    totals = world.totals().reshape(-1, 2, 3).sum(axis=0)
    return totals.astype(int).tolist()


def player(name, device="cpu"):
    net = load(name).to(device)

    @torch.no_grad()
    def choose(seen):
        return sample(net(seen.to(device))[0]).cpu()

    return choose


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("nets", nargs="+", help="nets and scripted bots to check")
    parser.add_argument("--against", default="planner")
    parser.add_argument("--device", default="cpu")
    options = parser.parse_args()

    def named(name):
        return name if name in SCRIPTED else player(name, options.device)

    print(f"against {options.against}: kills, deaths, of them own fault")
    print(f"{'':>20}{'one on one':>34}{'12 on 12':>38}")
    for name in options.nets:
        line = f"{name:>20}"
        for setting in (DUELS, CROWD):
            mine, its = fight(named(name), named(options.against), **setting)
            ratio = mine[0] / max(mine[1], 1)
            line += f"{mine[0]:>7} {mine[1]:>5} {mine[2]:>4}  :{its[0]:>6} {its[1]:>5} {its[2]:>4}"
            line += f"  {ratio:4.2f}"
        print(line, flush=True)

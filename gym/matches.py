import argparse

import crustank
import numpy as np
import torch

from ppo import sample
from train import NETS, SCRIPTED, load

DECISIONS_PER_SECOND = 30 / crustank.DECISION_TICKS
SECONDS = 60
DUELS = {"size": 32, "each": 1, "arenas": 128}
CROWD = {"size": 128, "each": 30, "arenas": 8}


def fight(first, second, size, each, arenas, seconds=SECONDS):
    sides = (first, second)
    roles = [one if isinstance(one, str) else "outside" for one in sides] * each
    world = crustank.Arenas([(size, roles)] * arenas, seed=11)
    torch.manual_seed(11)
    driven = [side for side, role in enumerate(roles[:2]) if role == "outside"]

    seen = world.observations()
    actions = np.zeros(len(seen), dtype=np.uint8)
    for _ in range(round(seconds * DECISIONS_PER_SECOND)):
        for place, side in enumerate(driven):
            seats = slice(place, None, len(driven))
            actions[seats] = sides[side](torch.from_numpy(seen[seats]))
        seen = world.step(actions)[0]

    totals = world.totals().reshape(-1, 2, 2).sum(axis=0)
    return totals.astype(int).tolist()


def noise(seen):
    return torch.randint(0, crustank.ACTIONS, (len(seen),))


def player(name):
    net = load(name)

    @torch.no_grad()
    def choose(seen):
        return sample(net(seen)[0])

    return choose


def ratio(kills, deaths):
    return kills / max(deaths, 1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("nets", nargs="*", help="nets to check, all saved ones by default")
    names = parser.parse_args().nets or sorted(path.stem for path in NETS.glob("*.pt"))

    players = {"noise": noise} | {f"net {name}": player(name) for name in names}
    players |= {name: name for name in SCRIPTED[1:]}

    print("one on one, kills : kills")
    print(f"{'':>16}" + "".join(f"{name:>14}" for name in SCRIPTED))
    for who, choose in players.items():
        cells = ""
        for against in SCRIPTED:
            (won, _), (lost, _) = fight(choose, against, **DUELS)
            cells += f"{won:>8}:{lost:<5}"
        print(f"{who:>16}{cells}")

    print("\n30 on 30 against hunters")
    print(f"{'':>16}{'kills':>14}{'deaths':>14}{'kills per death':>20}")
    for who, choose in players.items():
        (won, died), (lost, fell) = fight(choose, "hunter", **CROWD)
        print(
            f"{who:>16}{won:>8}:{lost:<5}{died:>8}:{fell:<5}"
            f"{ratio(won, died):>12.2f}:{ratio(lost, fell):<.2f}"
        )

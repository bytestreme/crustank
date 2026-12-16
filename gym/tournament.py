import argparse

import torch

from matches import DUELS, fight, player
from train import SCRIPTED

ANCHOR = "hunter"
ANCHOR_RATING = 1000


def ratings(kills):
    scores = (kills + 0.5) / (kills + kills.T + 1)
    others = ~torch.eye(len(scores), dtype=torch.bool)
    strength = torch.zeros(len(scores), requires_grad=True)
    optimizer = torch.optim.LBFGS(
        [strength], max_iter=500, line_search_fn="strong_wolfe"
    )

    def loss():
        optimizer.zero_grad()
        expected = strength.unsqueeze(1) - strength.unsqueeze(0)
        missed = torch.nn.functional.binary_cross_entropy_with_logits(
            expected[others], scores[others]
        )
        missed.backward()
        return missed

    optimizer.step(loss)
    return strength.detach() * 400 / torch.log(torch.tensor(10.0))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("players", nargs="+", help="saved nets and scripted bots")
    names = parser.parse_args().players
    if ANCHOR not in names:
        names.append(ANCHOR)
    players = [name if name in SCRIPTED else player(name) for name in names]

    kills = torch.zeros(len(names), len(names))
    for one in range(len(names)):
        for other in range(one + 1, len(names)):
            (won, _), (lost, _) = fight(players[one], players[other], **DUELS)
            kills[one, other], kills[other, one] = won, lost

    rating = ratings(kills)
    scores = kills / (kills + kills.T).clamp(min=1)
    rating += ANCHOR_RATING - rating[names.index(ANCHOR)]
    order = rating.argsort(descending=True).tolist()

    header = "".join(f"{place:>6}" for place in range(1, len(order) + 1))
    print(f"{'':>18} {'rating':>7}{header}")
    for place, one in enumerate(order, 1):
        cells = "".join(
            f"{'·':>6}" if one == other else f"{scores[one, other]:6.0%}"
            for other in order
        )
        print(f"{place:>2} {names[one]:>15} {rating[one]:7.0f}{cells}")

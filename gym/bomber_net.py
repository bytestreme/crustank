from pathlib import Path

import crustank
import torch
from torch import nn

from ppo import layer

NETS = Path(__file__).parent / "nets" / "bombers"
PICTURE = crustank.PLANES * crustank.WINDOW**2
FORBIDDEN = -1e9


class BomberNet(nn.Module):
    def __init__(self, width=128):
        super().__init__()
        self.eyes = nn.Sequential(
            nn.Conv2d(crustank.PLANES, 24, 3),
            nn.ReLU(),
            nn.Conv2d(24, 32, 3),
            nn.ReLU(),
            nn.Conv2d(32, 32, 3),
            nn.ReLU(),
            nn.Flatten(),
        )
        seen = 32 * (crustank.WINDOW - 6) ** 2 + crustank.OUTLOOK - PICTURE
        self.mind = nn.Sequential(layer(seen, width, 2**0.5), nn.ReLU())
        self.policy = layer(width, crustank.ACTIONS, 0.01)
        self.value = layer(width, 1, 1.0)

    def forward(self, seen):
        picture, rest = seen[:, :PICTURE], seen[:, PICTURE:]
        side = crustank.WINDOW
        shapes = self.eyes(picture.reshape(-1, crustank.PLANES, side, side))
        features = self.mind(torch.cat([shapes, rest], dim=1))
        safe = rest[:, crustank.NUMBERS :] > 0
        allowed = safe | ~safe.any(dim=1, keepdim=True)
        scores = torch.where(allowed, self.policy(features), FORBIDDEN)
        return scores.log_softmax(-1), self.value(features).squeeze(-1)


def save(net, name):
    path = NETS / f"{name}.pt"
    path.parent.mkdir(parents=True, exist_ok=True)
    torch.save({key: value.cpu() for key, value in net.state_dict().items()}, path)


def load(name):
    net = BomberNet()
    net.load_state_dict(torch.load(NETS / f"{name}.pt", weights_only=True))
    return net

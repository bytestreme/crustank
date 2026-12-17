import copy

import torch

from ppo import sample

REMEMBERED = 0.995
EVERYONE_PLAYS = 0.05


class Rivals:
    def __init__(self, slots, device="cpu"):
        self.slots = slots
        self.device = device
        self.versions = []
        self.strength = []
        self.playing = [0] * slots

    def add(self, net):
        self.versions.append(copy.deepcopy(net).requires_grad_(False))
        self.strength.append(0.5)

    def draw(self):
        weights = torch.tensor(self.strength) ** 2 + EVERYONE_PLAYS**2
        chosen = torch.multinomial(weights, self.slots, replacement=True)
        self.playing = chosen.tolist()

    @torch.no_grad()
    def act(self, slot, seen):
        version = self.versions[self.playing[slot]]
        chances, _ = version(torch.from_numpy(seen).to(self.device))
        return sample(chances).cpu().numpy()

    def record(self, slot, kills, deaths):
        fights = kills + deaths
        if fights == 0:
            return
        index = self.playing[slot]
        forgotten = 1 - REMEMBERED**fights
        self.strength[index] += forgotten * (kills / fights - self.strength[index])

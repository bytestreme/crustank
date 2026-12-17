import crustank
import numpy as np

from arena_env import NETS


class BomberEnv:
    def __init__(self, crowds, seed=0, rivals=None, death=1.0):
        self.crowds = crowds
        self.rivals = rivals
        plans = []
        drivers = []
        kinds = []
        for kind, crowd in enumerate(crowds):
            names = [name for name, count in crowd.cast.items() for _ in range(count)]
            roles = ["outside" if name in NETS else name for name in names]
            plans += [(crowd.size, roles)] * crowd.arenas
            outside = [name for name in names if name in NETS] * crowd.arenas
            drivers += outside
            kinds += [kind] * len(outside)

        drivers = np.array(drivers)
        self.learners = np.flatnonzero(drivers == "learner")
        self.past = np.flatnonzero(drivers == "past")
        self.kinds = np.array(kinds)[self.learners]
        self.num_envs = len(self.learners)
        self.arenas = crustank.BomberArenas(plans, seed, death)
        self.seen = self.arenas.observations()

    def slots(self):
        for slot in range(self.rivals.slots if self.rivals else 0):
            yield slot, self.past[slot :: self.rivals.slots]

    def refresh(self):
        self.seen = self.arenas.refresh()
        return self.seen[self.learners]

    def advice(self):
        return self.arenas.advice()[self.learners]

    def step(self, actions):
        everyone = np.zeros(len(self.learners) + len(self.past), dtype=np.uint8)
        everyone[self.learners] = actions
        for slot, seats in self.slots():
            everyone[seats] = self.rivals.act(slot, self.seen[seats])

        self.seen, rewards, kills, alive, died, steered = self.arenas.step(everyone)
        for slot, seats in self.slots():
            self.rivals.record(slot, int(kills[seats].sum()), int(died[seats].sum()))

        mine = self.learners
        info = {"kills": kills[mine], "alive": alive[mine], "steered": steered[mine]}
        return self.seen[mine], rewards[mine], died[mine], info

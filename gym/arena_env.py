from dataclasses import dataclass

import crustank
import numpy as np
from gymnasium import spaces
from gymnasium.vector import AutoresetMode, VectorEnv
from gymnasium.vector.utils import batch_space

NETS = ("learner", "past")


@dataclass(frozen=True)
class Crowd:
    arenas: int
    size: int
    cast: dict[str, int]

    def __str__(self):
        cast = " ".join(f"{count} {name}" for name, count in self.cast.items())
        return f"{self.size} tiles: {cast}"


class ArenaEnv(VectorEnv):
    metadata = {"autoreset_mode": AutoresetMode.NEXT_STEP, "render_modes": []}

    def __init__(self, crowds, seed=0, rivals=None, death=1.0):
        self.crowds = crowds
        self.rivals = rivals
        self.seed = seed
        self.death = death
        self.plans = []
        drivers = []
        kinds = []
        for kind, crowd in enumerate(crowds):
            names = [name for name, count in crowd.cast.items() for _ in range(count)]
            roles = ["outside" if name in NETS else name for name in names]
            self.plans += [(crowd.size, roles)] * crowd.arenas
            outside = [name for name in names if name in NETS] * crowd.arenas
            drivers += outside
            kinds += [kind] * len(outside)

        drivers = np.array(drivers)
        self.learners = np.flatnonzero(drivers == "learner")
        self.past = np.flatnonzero(drivers == "past")
        self.kinds = np.array(kinds)[self.learners]
        self.num_envs = len(self.learners)
        self.single_observation_space = spaces.Box(
            -4.0, 4.0, (crustank.OBSERVATION,), np.float32
        )
        self.single_action_space = spaces.Discrete(crustank.ACTIONS)
        self.observation_space = batch_space(
            self.single_observation_space, self.num_envs
        )
        self.action_space = batch_space(self.single_action_space, self.num_envs)
        self.arenas = None
        self.seen = None

    def slots(self):
        for slot in range(self.rivals.slots if self.rivals else 0):
            yield slot, self.past[slot :: self.rivals.slots]

    def reset(self, *, seed=None, options=None):
        if seed is not None:
            self.seed = seed
        self.arenas = crustank.Arenas(self.plans, self.seed, self.death)
        self.seen = self.arenas.observations()
        return self.seen[self.learners], {}

    def refresh(self):
        self.seen = self.arenas.refresh()
        return self.seen[self.learners]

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
        never = np.zeros(self.num_envs, dtype=bool)
        return self.seen[mine], rewards[mine], died[mine], never, info

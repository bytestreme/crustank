import time

import crustank
import numpy as np

from arena_env import ArenaEnv, Crowd

SECONDS = 2.0


def measure(crowd):
    env = ArenaEnv([crowd], seed=1)
    env.reset()
    rng = np.random.default_rng(1)
    calls = 0
    started = time.perf_counter()
    while time.perf_counter() - started < SECONDS:
        env.step(rng.integers(0, crustank.ACTIONS, env.num_envs))
        calls += 1
    decisions = calls * env.num_envs / (time.perf_counter() - started)
    real = calls * crowd.arenas * crustank.DECISION_TICKS / 30 / SECONDS
    print(
        f"{crowd.arenas:4} x {str(crowd):32} {decisions:9,.0f} decisions/s, "
        f"{real:7,.0f}x real time"
    )


for crowd in (
    Crowd(1, 32, {"learner": 1, "hunter": 1}),
    Crowd(256, 32, {"learner": 1, "still": 1}),
    Crowd(256, 32, {"learner": 1, "hunter": 1}),
    Crowd(32, 64, {"learner": 8, "hunter": 8}),
    Crowd(8, 128, {"learner": 30, "hunter": 30}),
):
    measure(crowd)

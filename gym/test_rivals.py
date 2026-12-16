import unittest

import crustank
import numpy as np
import torch

from arena_env import ArenaEnv, Crowd
from ppo import Net
from rivals import Rivals

WAIT = 0
FIRE = 5


def always(action):
    net = Net(crustank.OBSERVATION, crustank.ACTIONS, width=8)
    with torch.no_grad():
        net.policy.weight.zero_()
        net.policy.bias.zero_()
        net.policy.bias[action] = 100.0
    return net


def pool(*actions, playing):
    rivals = Rivals(slots=len(playing))
    for action in actions:
        rivals.add(always(action))
    rivals.playing = playing
    return rivals


class RivalsTest(unittest.TestCase):
    def test_saved_version_does_not_learn_with_the_original(self):
        net = always(3)
        rivals = Rivals(slots=1)
        rivals.add(net)

        with torch.no_grad():
            net.policy.bias[3] = 0.0
            net.policy.bias[4] = 100.0

        seen = np.zeros((6, crustank.OBSERVATION), dtype=np.float32)
        self.assertEqual(rivals.act(0, seen).tolist(), [3] * 6)

    def test_strong_versions_play_more_often_but_weak_ones_stay(self):
        torch.manual_seed(1)
        rivals = pool(WAIT, WAIT, playing=[0, 1] + [0] * 998)
        rivals.record(0, kills=0, deaths=1000)
        rivals.record(1, kills=800, deaths=200)

        rivals.draw()

        weak = rivals.playing.count(0)
        self.assertGreater(weak, 0)
        self.assertLess(weak, 50)

    def test_strength_is_the_share_of_won_fights(self):
        rivals = pool(WAIT, playing=[0])
        rivals.record(0, kills=3000, deaths=1000)
        self.assertAlmostEqual(rivals.strength[0], 0.75, places=3)


class ArenaEnvTest(unittest.TestCase):
    crowds = [
        Crowd(2, 32, {"learner": 1, "still": 1}),
        Crowd(2, 32, {"past": 2, "hunter": 1, "learner": 1}),
    ]

    def test_seats_are_shared_out_by_name(self):
        env = ArenaEnv(self.crowds, rivals=pool(WAIT, playing=[0, 0]))

        self.assertEqual(env.learners.tolist(), [0, 1, 4, 7])
        self.assertEqual(env.past.tolist(), [2, 3, 5, 6])
        self.assertEqual(env.kinds.tolist(), [0, 0, 1, 1])
        self.assertEqual(env.num_envs, 4)

    def test_learners_and_versions_drive_their_own_tanks(self):
        env = ArenaEnv(self.crowds, seed=4, rivals=pool(WAIT, FIRE, playing=[0, 1]))
        env.reset()

        _, _, _, _, info = env.step(np.array([WAIT, FIRE, WAIT, FIRE]))

        self.assertTrue(info["steered"].all())
        reload = env.seen[:, 4] > 0
        self.assertEqual(
            reload.tolist(), [False, True, False, True, False, False, True, True]
        )

    def test_version_looks_from_its_own_tank(self):
        rivals = pool(WAIT, playing=[0])
        env = ArenaEnv([Crowd(3, 32, {"learner": 1, "past": 1})], rivals=rivals)
        env.reset()
        expected = env.seen[1::2].copy()
        shown = []
        rivals.act = lambda slot, seen: shown.append(seen) or np.zeros(len(seen))

        env.step(np.zeros(3))

        np.testing.assert_array_equal(shown[0], expected)

    def test_fights_are_counted_for_the_version_that_played(self):
        rivals = pool(WAIT, WAIT, WAIT, playing=[2, 0])
        crowds = [Crowd(32, 32, {"past": 1, "hunter": 1, "learner": 1})]
        env = ArenaEnv(crowds, seed=4, rivals=rivals)
        env.reset()

        for _ in range(100):
            env.step(np.zeros(32))

        self.assertLess(rivals.strength[0], 0.48)
        self.assertEqual(rivals.strength[1], 0.5)
        self.assertLess(rivals.strength[2], 0.48)


if __name__ == "__main__":
    unittest.main()

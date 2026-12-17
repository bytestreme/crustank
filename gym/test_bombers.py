import unittest

import crustank
import numpy as np
import torch

from arena_env import Crowd
from bomber_env import BomberEnv
from bomber_net import BomberNet
from rivals import Rivals


def outlook(*safe):
    seen = torch.rand(1, crustank.OUTLOOK)
    seen[0, -crustank.ACTIONS :] = 0
    for action in safe:
        seen[0, action - crustank.ACTIONS] = 1
    return seen


class NetTest(unittest.TestCase):
    def test_certain_death_is_never_chosen(self):
        chances, _ = BomberNet()(outlook(2, 7))
        chances = chances.exp()[0]
        self.assertAlmostEqual(float(chances[[2, 7]].sum()), 1.0, places=5)
        self.assertEqual(float(chances[0]), 0.0)

    def test_everything_is_allowed_when_nothing_is_safe(self):
        chances, _ = BomberNet()(outlook())
        self.assertTrue(bool((chances.exp() > 0).all()))

    def test_forbidden_actions_do_not_break_learning(self):
        net = BomberNet()
        chances, value = net(outlook(1, 3))
        (-(chances.exp() * chances).sum() + value.sum()).backward()
        self.assertTrue(all(one.grad.isfinite().all() for one in net.parameters()))


class EnvTest(unittest.TestCase):
    def test_learners_and_past_nets_share_the_arenas(self):
        rivals = Rivals(2)
        rivals.add(BomberNet())
        rivals.draw()
        crowds = [Crowd(3, 32, {"learner": 2, "past": 1, "planner": 1})]
        env = BomberEnv(crowds, 1, rivals)

        seen = env.refresh()
        self.assertEqual(seen.shape, (6, crustank.OUTLOOK))
        advice = env.advice()
        self.assertEqual(advice.shape, (6,))
        for _ in range(50):
            seen, rewards, died, info = env.step(np.zeros(6, dtype=np.uint8))
        self.assertEqual((seen.shape[0], len(rewards), len(died)), (6, 6, 6))
        self.assertTrue(info["alive"].any())


if __name__ == "__main__":
    unittest.main()

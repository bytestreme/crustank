import unittest

import torch

from tournament import ratings


class RatingsTest(unittest.TestCase):
    def test_ten_to_one_is_four_hundred_points(self):
        kills = torch.tensor([[0.0, 1e6], [1e5, 0.0]])
        strong, weak = ratings(kills).tolist()
        self.assertAlmostEqual(strong - weak, 400, delta=1)

    def test_rating_agrees_with_every_pair(self):
        true = torch.tensor([0.0, 150.0, 400.0])
        gap = true.unsqueeze(1) - true.unsqueeze(0)
        kills = 1e6 / (1 + 10 ** (-gap / 400))
        found = ratings(kills)
        torch.testing.assert_close(found - found[0], true, atol=1.0, rtol=0.0)

    def test_clean_sweep_stays_finite(self):
        kills = torch.tensor([[0.0, 1000.0], [0.0, 0.0]])
        strong, weak = ratings(kills).tolist()
        self.assertGreater(strong - weak, 800)
        self.assertLess(strong - weak, 2000)


if __name__ == "__main__":
    unittest.main()

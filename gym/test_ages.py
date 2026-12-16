import unittest

import numpy as np

from ages import most_typical, title


class AgesTest(unittest.TestCase):
    def test_shows_the_fight_closest_to_the_average(self):
        young = np.array([[0, 9], [2, 4], [9, 0], [3, 5]])
        old = np.array([[9, 9], [0, 0], [1, 1], [4, 4]])
        self.assertEqual(most_typical([young, old]), 3)

    def test_title_tells_the_age_in_words(self):
        self.assertEqual(title(0), "untrained")
        self.assertEqual(title(0.5), "500 thousand decisions")
        self.assertEqual(title(1), "1 million decisions")
        self.assertEqual(title(40), "40 million decisions")


if __name__ == "__main__":
    unittest.main()

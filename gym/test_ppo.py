import unittest

import torch

from ppo import Batch, Net, Settings, advantages, chance_of, sample, update


def column(*numbers):
    return torch.tensor(numbers, dtype=torch.float32).unsqueeze(1)


def flags(*marks):
    return torch.tensor(marks, dtype=torch.bool).unsqueeze(1)


class AdvantagesTest(unittest.TestCase):
    def test_late_reward_reaches_earlier_steps(self):
        result = advantages(
            rewards=column(0, 0, 1),
            values=column(0, 0, 0),
            next_values=column(0, 0, 0),
            terminated=flags(False, False, True),
            over=flags(False, False, True),
            discount=0.5,
            smoothing=1.0,
        )
        torch.testing.assert_close(result, column(0.25, 0.5, 1.0))

    def test_exact_forecast_leaves_no_surprise(self):
        result = advantages(
            rewards=column(0, 0, 1),
            values=column(0.25, 0.5, 1.0),
            next_values=column(0.5, 1.0, 7.0),
            terminated=flags(False, False, True),
            over=flags(False, False, True),
            discount=0.5,
            smoothing=0.9,
        )
        torch.testing.assert_close(result, column(0, 0, 0))

    def test_next_duel_does_not_leak_into_the_previous_one(self):
        result = advantages(
            rewards=column(0, 5),
            values=column(0, 0),
            next_values=column(3, 0),
            terminated=flags(True, True),
            over=flags(True, True),
            discount=0.5,
            smoothing=1.0,
        )
        torch.testing.assert_close(result, column(0, 5))

    def test_cut_duel_counts_the_future_it_did_not_play(self):
        result = advantages(
            rewards=column(0, 5),
            values=column(0, 0),
            next_values=column(3, 0),
            terminated=flags(False, True),
            over=flags(True, True),
            discount=0.5,
            smoothing=1.0,
        )
        torch.testing.assert_close(result, column(1.5, 5))


class UpdateTest(unittest.TestCase):
    def test_learns_the_action_that_matches_what_it_sees(self):
        torch.manual_seed(1)
        net = Net(4, 4, width=32)
        optimizer = torch.optim.Adam(net.parameters(), lr=3e-3)
        settings = Settings(discount=0.99, minibatch=256)
        for _ in range(40):
            right = torch.randint(0, 4, (1024,))
            seen = torch.nn.functional.one_hot(right, 4).float()
            with torch.no_grad():
                chances, values = net(seen)
            actions = sample(chances)
            rewards = (actions == right).float()
            update(
                net,
                optimizer,
                Batch(
                    seen=seen,
                    actions=actions,
                    chances=chance_of(chances, actions),
                    advantages=rewards - values,
                    returns=rewards,
                    steered=torch.ones(1024, dtype=torch.bool),
                ),
                settings,
            )
        chances, values = net(torch.eye(4))
        self.assertGreater(chances.exp().diagonal().min().item(), 0.9)
        self.assertGreater(values.min().item(), 0.8)

    def test_one_batch_cannot_push_the_behaviour_far(self):
        torch.manual_seed(1)
        net = Net(4, 4, width=32)
        optimizer = torch.optim.Adam(net.parameters(), lr=3e-3)
        seen = torch.randn(1024, 4)
        with torch.no_grad():
            chances, values = net(seen)
        actions = sample(chances)
        gain = (actions == 0).float()
        update(
            net,
            optimizer,
            Batch(
                seen,
                actions,
                chance_of(chances, actions),
                gain,
                values,
                torch.ones(1024, dtype=torch.bool),
            ),
            Settings(discount=0.99, epochs=50, minibatch=256),
        )
        favourite = net(seen)[0].exp()[:, 0].mean().item()
        self.assertGreater(favourite, 0.27)
        self.assertLess(favourite, 0.45)

    def test_sample_left_over_from_the_last_batch_does_no_harm(self):
        torch.manual_seed(1)
        net = Net(4, 4, width=32)
        optimizer = torch.optim.Adam(net.parameters(), lr=3e-3)
        count = 257
        seen = torch.rand(count, 4)
        with torch.no_grad():
            chances, values = net(seen)
        actions = sample(chances)
        update(
            net,
            optimizer,
            Batch(
                seen,
                actions,
                chance_of(chances, actions),
                torch.rand(count),
                values + 1,
                torch.ones(count, dtype=torch.bool),
            ),
            Settings(discount=0.99, epochs=1, minibatch=256),
        )
        for weight in net.parameters():
            self.assertTrue(weight.isfinite().all())

    def test_steps_without_the_wheel_do_not_teach_actions(self):
        torch.manual_seed(1)
        net = Net(4, 4, width=32)
        optimizer = torch.optim.Adam(net.parameters(), lr=3e-3)
        seen = torch.eye(4).repeat(256, 1)
        steered = seen[:, 0] == 1
        with torch.no_grad():
            chances, values = net(seen)
        actions = sample(chances)
        gain = torch.where(steered, (actions == 1).float(), (actions == 2).float() * 9)
        update(
            net,
            optimizer,
            Batch(
                seen, actions, chance_of(chances, actions), gain, values + 1, steered
            ),
            Settings(discount=0.99, epochs=50, minibatch=256),
        )
        after = net(torch.eye(4))[0].exp()
        self.assertGreater(after[0, 1].item(), 0.27)
        self.assertLess(after[:, 2].max().item(), 0.27)


if __name__ == "__main__":
    unittest.main()

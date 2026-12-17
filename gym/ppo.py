from dataclasses import dataclass

import torch
from torch import nn


@dataclass(frozen=True)
class Settings:
    discount: float
    smoothing: float = 0.95
    clip: float = 0.2
    curiosity: float = 0.01
    epochs: int = 4
    minibatch: int = 4096
    longest_step: float = 0.5


@dataclass(frozen=True)
class Batch:
    seen: torch.Tensor
    actions: torch.Tensor
    chances: torch.Tensor
    advantages: torch.Tensor
    returns: torch.Tensor
    steered: torch.Tensor


class Net(nn.Module):
    def __init__(self, observation, actions, width=256):
        super().__init__()
        self.body = nn.Sequential(
            layer(observation, width, 2**0.5),
            nn.Tanh(),
            layer(width, width, 2**0.5),
            nn.Tanh(),
        )
        self.policy = layer(width, actions, 0.01)
        self.value = layer(width, 1, 1.0)

    def forward(self, seen):
        features = self.body(seen)
        return self.policy(features).log_softmax(-1), self.value(features).squeeze(-1)


def layer(inputs, outputs, gain):
    linear = nn.Linear(inputs, outputs)
    nn.init.orthogonal_(linear.weight, gain)
    nn.init.zeros_(linear.bias)
    return linear


def sample(chances):
    return torch.multinomial(chances.exp(), 1).squeeze(-1)


def chance_of(chances, actions):
    return chances.gather(-1, actions.unsqueeze(-1)).squeeze(-1)


def advantages(rewards, values, next_values, terminated, over, discount, smoothing):
    result = torch.zeros_like(rewards)
    carried = torch.zeros_like(rewards[0])
    for step in reversed(range(len(rewards))):
        future = torch.where(terminated[step], 0.0, next_values[step])
        surprise = rewards[step] + discount * future - values[step]
        carried = torch.where(over[step], 0.0, carried)
        carried = surprise + discount * smoothing * carried
        result[step] = carried
    return result


def update(net, optimizer, batch, settings):
    device = batch.seen.device
    totals = torch.zeros(4, device=device)
    count = 0
    samples = len(batch.seen)
    batches = max(1, round(samples / settings.minibatch))
    for _ in range(settings.epochs):
        for chosen in torch.randperm(samples).to(device).tensor_split(batches):
            chances, values = net(batch.seen[chosen])
            value_loss = (values - batch.returns[chosen]).pow(2).mean()

            chances, chosen = chances[batch.steered[chosen]], chosen[batch.steered[chosen]]
            gain = batch.advantages[chosen]
            gain = (gain - gain.mean()) / (gain.std() + 1e-8)

            shift = chance_of(chances, batch.actions[chosen]) - batch.chances[chosen]
            ratio = shift.exp()
            limited = ratio.clamp(1 - settings.clip, 1 + settings.clip)
            policy_loss = -torch.min(ratio * gain, limited * gain).mean()
            entropy = -(chances.exp() * chances).sum(-1).mean()

            loss = policy_loss + 0.5 * value_loss - settings.curiosity * entropy
            optimizer.zero_grad()
            loss.backward()
            nn.utils.clip_grad_norm_(net.parameters(), settings.longest_step)
            optimizer.step()

            moved = (ratio - 1 - shift).mean()
            totals += torch.stack([policy_loss, value_loss, entropy, moved]).detach()
            count += 1
    policy_loss, value_loss, entropy, moved = (totals / count).tolist()
    return {
        "policy_loss": policy_loss,
        "value_loss": value_loss,
        "entropy": entropy,
        "moved": moved,
    }

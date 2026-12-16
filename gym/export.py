import argparse
from pathlib import Path

import crustank
import numpy as np
import onnx
import onnxruntime
import torch
from torch import nn

from train import load

TARGET = Path(__file__).parent.parent / "bots" / "nets"


class Policy(nn.Module):
    def __init__(self, net):
        super().__init__()
        self.net = net

    def forward(self, seen):
        return self.net(seen)[0].exp()


def export(name, path):
    policy = Policy(load(name)).eval()
    path.parent.mkdir(parents=True, exist_ok=True)
    torch.onnx.export(
        policy,
        (torch.zeros(1, crustank.OBSERVATION),),
        path,
        input_names=["observation"],
        output_names=["chances"],
        external_data=False,
        verbose=False,
    )
    forget_origin(path)
    return policy


def forget_origin(path):
    model = onnx.load(path)
    graph = model.graph
    for part in (graph, *graph.node, *graph.value_info, *graph.input, *graph.output):
        del part.metadata_props[:]
    onnx.save(model, path)


def largest_difference(policy, path):
    session = onnxruntime.InferenceSession(path)
    arenas = crustank.Arenas([(64, ["outside"] * 16)] * 8, seed=3)
    largest = 0.0
    for seen in arenas.observations():
        seen = seen[np.newaxis]
        (exported,) = session.run(None, {"observation": seen})
        with torch.no_grad():
            original = policy(torch.from_numpy(seen)).numpy()
        largest = max(largest, float(abs(exported - original).max()))
    return largest


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("name", help="saved net to export")
    name = parser.parse_args().name

    path = TARGET / f"{name.replace('/', '-')}.onnx"
    policy = export(name, path)
    print(
        f"{path.name}: {path.stat().st_size / 1024:.0f} KB, "
        f"differs from the original by {largest_difference(policy, path):.1e}"
    )

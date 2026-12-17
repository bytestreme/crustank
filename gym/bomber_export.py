import argparse

import crustank
import numpy as np
import onnxruntime
import torch

from bomber_net import load
from export import TARGET, Policy, forget_origin


def export(name, path):
    policy = Policy(load(name)).eval()
    torch.onnx.export(
        policy,
        (torch.zeros(1, crustank.OUTLOOK),),
        path,
        input_names=["outlook"],
        output_names=["chances"],
        external_data=False,
        verbose=False,
    )
    forget_origin(path)
    return policy


def largest_difference(policy, path):
    session = onnxruntime.InferenceSession(path)
    arenas = crustank.BomberArenas([(64, ["outside"] * 16)] * 8, seed=3)
    largest = 0.0
    for seen in arenas.observations():
        seen = seen[np.newaxis]
        (exported,) = session.run(None, {"outlook": seen})
        with torch.no_grad():
            original = policy(torch.from_numpy(seen)).numpy()
        largest = max(largest, float(abs(exported - original).max()))
    return largest


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("name", help="saved net to export")
    parser.add_argument("--to", default="bomber", help="name of the file in bots/nets")
    options = parser.parse_args()

    path = TARGET / f"{options.to}.onnx"
    policy = export(options.name, path)
    print(
        f"{path.name}: {path.stat().st_size / 1024:.0f} KB, "
        f"differs from the original by {largest_difference(policy, path):.1e}"
    )

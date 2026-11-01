#!/usr/bin/env python3
"""Export the scene concept set's prompt vectors (ADR 0029, plan §6.7).

Encodes each prompt of mochi-core's scene concept set with the SigLIP 2
text encoder the cutoffs were measured with, and writes the L2-normalized
vectors as little-endian float32 rows, in PROMPTS order, to the file
mochi-core embeds. Also prints the model's logit scale and bias.

  python export_scene_concepts.py ../mochi-core/src/scene/prompts-v1.f32

Needs open_clip_torch 3.3.0 and torch (CPU is enough).
"""

import sys
from pathlib import Path

import numpy as np
import open_clip
import torch

MODEL, PRETRAINED = "ViT-B-16-SigLIP2-256", "webli"

# Must match `PROMPTS` in mochi-core/src/scene.rs, in order.
PROMPTS = [
    "a photo of the milky way.",
    "a photo of the moon.",
    "a photo of a waterfall.",
    "a photo of a lake.",
    "a photo of fireworks.",
    "a photo of a city skyline at night.",
    "a photo of construction cranes.",
    "a photo of a baseball game.",
    "a photo of a bird.",
    "a photo of a mammal.",
    "a photo of the northern lights.",
    "a photo of a green aurora.",
    "a photo of a red aurora.",
    "a photo of a total solar eclipse with the corona.",
    "a photo of a crescent moon.",
    "a photo of a full moon.",
    "a photo of the sun.",
    "a photo of the moon behind clouds.",
]


def main() -> None:
    out = Path(sys.argv[1])
    model, _, _ = open_clip.create_model_and_transforms(MODEL, pretrained=PRETRAINED)
    model.eval()
    tokenizer = open_clip.get_tokenizer(MODEL)
    with torch.no_grad():
        vectors = model.encode_text(tokenizer(PROMPTS)).float()
        vectors = vectors / vectors.norm(dim=-1, keepdim=True)
    out.write_bytes(vectors.numpy().astype("<f4").tobytes())
    print(f"{len(PROMPTS)} prompts x {vectors.shape[1]} -> {out}")
    print(f"logit scale (exp) {model.logit_scale.exp().item()!r}")
    print(f"logit bias {model.logit_bias.item()!r}")


if __name__ == "__main__":
    main()

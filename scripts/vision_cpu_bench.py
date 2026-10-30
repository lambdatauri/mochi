#!/usr/bin/env python3
"""CPU gate benchmark for the vision packs (not product code).

Times decode + preprocess + forward per image on CPU with a fixed thread
count, for open_clip image towers (SigLIP 2 sizes, BioCLIP 2) and for
MegaDetector. Run each kind from the venv that has its packages:

  venv/bin/python   vision_cpu_bench.py clip --model M --pretrained P --inputs ids.json
  mdvenv/bin/python vision_cpu_bench.py megadetector --inputs ids.json

`--inputs` is a JSON list of asset IDs (previews) or of crop image paths.
"""

from __future__ import annotations

import argparse
import json
import os
import resource
import sqlite3
import time
from pathlib import Path

DB = Path.home() / ".local/share/mochi/library.sqlite"
CACHE = Path.home() / ".cache/mochi"


def resolve(inputs: list[str]) -> list[Path]:
    if all(Path(i).suffix for i in inputs):
        return [Path(i) for i in inputs]
    con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    rows = dict(con.execute("SELECT asset_id, preview_path FROM previews WHERE status = 'ready'"))
    con.close()
    return [CACHE / rows[i] for i in inputs if i in rows]


def peak_rss_mb() -> float:
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 1024


def bench_clip(a, paths):
    import open_clip
    import torch
    from PIL import Image

    model, _, preprocess = open_clip.create_model_and_transforms(a.model, pretrained=a.pretrained or None)
    visual = model.visual.eval()
    params = sum(p.numel() for p in visual.parameters())
    del model
    decode = prep = fwd = 0.0
    with torch.inference_mode():
        # Warm-up so one-time allocation is not counted.
        visual(preprocess(Image.open(paths[0]).convert("RGB")).unsqueeze(0))
        for i in range(0, len(paths), a.batch):
            batch = []
            for p in paths[i : i + a.batch]:
                t0 = time.perf_counter()
                im = Image.open(p).convert("RGB")
                t1 = time.perf_counter()
                batch.append(preprocess(im))
                t2 = time.perf_counter()
                decode += t1 - t0
                prep += t2 - t1
            t0 = time.perf_counter()
            visual(torch.stack(batch))
            fwd += time.perf_counter() - t0
    return {"model": a.model, "image_params_m": round(params / 1e6), "decode": decode, "prep": prep, "forward": fwd}


def bench_megadetector(a, paths):
    from megadetector.detection.run_detector import load_detector
    from PIL import Image

    det = load_detector("MDV5A")
    decode = fwd = 0.0
    det.generate_detections_one_image(Image.open(paths[0]).convert("RGB"), "warmup", detection_threshold=0.2)
    for p in paths:
        t0 = time.perf_counter()
        im = Image.open(p).convert("RGB")
        t1 = time.perf_counter()
        det.generate_detections_one_image(im, p.name, detection_threshold=0.2)
        fwd += time.perf_counter() - t1
        decode += t1 - t0
    return {"model": "MDV5A", "decode": decode, "prep": 0.0, "forward": fwd}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("kind", choices=["clip", "megadetector"])
    p.add_argument("--model")
    p.add_argument("--pretrained")
    p.add_argument("--inputs", required=True)
    p.add_argument("--limit", type=int, default=100)
    p.add_argument("--threads", type=int, default=8)
    p.add_argument("--batch", type=int, default=8)
    p.add_argument("--out", required=True)
    a = p.parse_args()

    os.environ["CUDA_VISIBLE_DEVICES"] = ""
    import torch

    torch.set_num_threads(a.threads)
    paths = resolve(json.loads(Path(a.inputs).read_text()))[: a.limit]
    r = (bench_clip if a.kind == "clip" else bench_megadetector)(a, paths)
    n = len(paths)
    total = r["decode"] + r["prep"] + r["forward"]
    r |= {
        "images": n,
        "threads": a.threads,
        "batch": a.batch if a.kind == "clip" else 1,
        "ms_per_image": {k: round(1000 * r[k] / n, 1) for k in ("decode", "prep", "forward")},
        "ms_total": round(1000 * total / n, 1),
        "img_per_s": round(n / total, 2),
        "peak_rss_mb": round(peak_rss_mb()),
    }
    for k in ("decode", "prep", "forward"):
        del r[k]
    with open(a.out, "a") as f:
        f.write(json.dumps(r) + "\n")
    print(json.dumps(r))


if __name__ == "__main__":
    main()

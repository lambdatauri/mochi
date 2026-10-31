#!/usr/bin/env python3
"""Animal detection and species experiment (not product code).

  detect    (MegaDetector venv)  boxes for animals, people, vehicles
  species   (pybioclip venv)     BioCLIP 2 names for each animal crop
  sheet                          local HTML page of crops and names

Input is a JSON list of asset IDs; previews come from Mochi's cache.
Private outputs stay in the experiment directory.
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import time
from pathlib import Path

from PIL import Image

DB = Path.home() / ".local/share/mochi/library.sqlite"
CACHE = Path.home() / ".cache/mochi"
CLASSES = {"1": "animal", "2": "person", "3": "vehicle"}


def preview_paths(ids: list[str]) -> dict[str, Path]:
    con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    rows = dict(con.execute("SELECT asset_id, preview_path FROM previews WHERE status = 'ready'"))
    con.close()
    return {i: CACHE / rows[i] for i in ids if i in rows}


def crop(path: Path, bbox: list[float], pad: float = 0.1) -> Image.Image:
    im = Image.open(path).convert("RGB")
    w, h = im.size
    x, y, bw, bh = bbox
    x0, y0 = max(0, (x - pad * bw) * w), max(0, (y - pad * bh) * h)
    x1, y1 = min(w, (x + bw * (1 + pad)) * w), min(h, (y + bh * (1 + pad)) * h)
    return im.crop((int(x0), int(y0), int(x1), int(y1)))


def cmd_detect(a):
    from megadetector.detection.run_detector import load_detector

    ids = json.loads(Path(a.ids).read_text())
    paths = preview_paths(ids)
    det = load_detector(a.model)
    out, start = {}, time.time()
    for n, (aid, path) in enumerate(paths.items(), 1):
        im = Image.open(path).convert("RGB")
        r = det.generate_detections_one_image(im, aid, detection_threshold=a.threshold)
        out[aid] = [
            {"class": CLASSES.get(d["category"], d["category"]), "conf": d["conf"], "bbox": d["bbox"]}
            for d in r.get("detections", [])
        ]
        if n % 100 == 0:
            print(f"{n}/{len(paths)} {n / (time.time() - start):.1f} img/s", flush=True)
    elapsed = time.time() - start
    Path(a.out).write_text(json.dumps({"model": a.model, "seconds": elapsed, "images": len(out), "detections": out}))
    animals = sum(any(d["class"] == "animal" and d["conf"] >= 0.5 for d in v) for v in out.values())
    print(f"{len(out)} images, {animals} with an animal at conf >= 0.5, {len(out) / elapsed:.1f} img/s")


def cmd_species(a):
    from bioclip import Rank, TreeOfLifeClassifier

    det = json.loads(Path(a.detections).read_text())["detections"]
    paths = preview_paths(list(det))
    clf = TreeOfLifeClassifier(device="cuda")
    crops_dir = Path(a.crops)
    crops_dir.mkdir(parents=True, exist_ok=True)
    jobs = []
    for aid, boxes in det.items():
        for k, d in enumerate(b for b in boxes if b["class"] == "animal" and b["conf"] >= a.min_conf):
            c = crop(paths[aid], d["bbox"])
            p = crops_dir / f"{aid}-{k}.jpg"
            c.save(p, quality=90)
            jobs.append({"asset": aid, "crop": str(p), "conf": d["conf"]})
    start = time.time()
    for rank in ("class", "species"):
        preds = clf.predict([j["crop"] for j in jobs], Rank[rank.upper()], k=3, batch_size=64)
        by_file: dict[str, list] = {}
        for pr in preds:
            by_file.setdefault(pr["file_name"], []).append(pr)
        for j in jobs:
            top = sorted(by_file.get(j["crop"], []), key=lambda r: -r["score"])
            j[rank] = [
                {
                    "name": r.get("common_name") or r.get(rank),
                    # pybioclip's `species` field already holds the binomial.
                    "taxon": r.get(rank),
                    "score": round(r["score"], 3),
                }
                for r in top
            ]
    elapsed = time.time() - start
    Path(a.out).write_text(json.dumps({"seconds": elapsed, "crops": jobs}, indent=1))
    print(f"{len(jobs)} crops, {elapsed:.1f} s")


def cmd_sheet(a):
    res = json.loads(Path(a.species).read_text())["crops"]
    parts = [
        "<!doctype html><meta charset=utf-8><title>Animal crops</title><style>"
        "body{font:13px system-ui;background:#111;color:#ddd;margin:16px}"
        ".g{display:flex;flex-wrap:wrap;gap:8px}figure{margin:0;width:220px}"
        "img{width:220px;height:160px;object-fit:contain;background:#000}"
        "figcaption{font-size:11px;color:#aaa}b{color:#eee}</style><div class=g>"
    ]
    # Relative paths: the sheet is served over a local HTTP server, because
    # the browser refuses file:// images.
    root = Path(a.out).resolve().parent
    for j in sorted(res, key=lambda j: -j["species"][0]["score"] if j["species"] else 0):
        sp = "<br>".join(f"{s['name']} <i>{s['taxon']}</i> {s['score']}" for s in j["species"])
        cl = j["class"][0]["name"] if j["class"] else "?"
        src = Path(j["crop"]).resolve().relative_to(root)
        parts.append(
            f"<figure><img loading=lazy src='{src}'><figcaption>"
            f"<b>{cl}</b> det {j['conf']:.2f}<br>{sp}<br>{j['asset'][:8]}</figcaption></figure>"
        )
    parts.append("</div>")
    Path(a.out).write_text("".join(parts))
    print(a.out)


def main():
    p = argparse.ArgumentParser()
    s = p.add_subparsers(dest="cmd", required=True)
    d = s.add_parser("detect")
    d.add_argument("--ids", required=True)
    d.add_argument("--out", required=True)
    d.add_argument("--model", default="MDV5A")
    d.add_argument("--threshold", type=float, default=0.2)
    sp = s.add_parser("species")
    sp.add_argument("--detections", required=True)
    sp.add_argument("--crops", required=True)
    sp.add_argument("--out", required=True)
    sp.add_argument("--min-conf", type=float, default=0.5)
    h = s.add_parser("sheet")
    h.add_argument("--species", required=True)
    h.add_argument("--out", required=True)
    a = p.parse_args()
    {"detect": cmd_detect, "species": cmd_species, "sheet": cmd_sheet}[a.cmd](a)


if __name__ == "__main__":
    main()

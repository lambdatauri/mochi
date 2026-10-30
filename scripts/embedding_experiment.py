#!/usr/bin/env python3
"""Image-embedding classification experiment (not product code).

Embeds Mochi previews with an open_clip model, then classifies them
zero-shot against text labels. Private data (embeddings, outputs) stays in
the experiment directory, never in the repository.

  embed     --model M --pretrained P --out DIR    embed every ready preview
  classify  --emb DIR --labels labels.txt --out results.json
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import time
from pathlib import Path

import numpy as np
import torch
from PIL import Image

DB = Path.home() / ".local/share/mochi/library.sqlite"
CACHE = Path.home() / ".cache/mochi"


def ready_previews() -> list[tuple[str, str]]:
    con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    rows = con.execute(
        "SELECT asset_id, preview_path FROM previews WHERE status = 'ready' ORDER BY asset_id"
    ).fetchall()
    con.close()
    return rows


class Previews(torch.utils.data.Dataset):
    def __init__(self, rows, preprocess):
        self.rows = rows
        self.preprocess = preprocess

    def __len__(self):
        return len(self.rows)

    def __getitem__(self, i):
        _, rel = self.rows[i]
        try:
            with Image.open(CACHE / rel) as im:
                return self.preprocess(im.convert("RGB")), i
        except Exception:  # noqa: BLE001 - a broken preview is skipped, not fatal
            return None, i


def collate(batch):
    ok = [(x, i) for x, i in batch if x is not None]
    bad = [i for x, i in batch if x is None]
    if not ok:
        return None, [], bad
    xs, idx = zip(*ok)
    return torch.stack(xs), list(idx), bad


def load(model_name: str, pretrained: str, device: str):
    import open_clip

    model, _, preprocess = open_clip.create_model_and_transforms(model_name, pretrained=pretrained)
    model = model.to(device).eval()
    if device == "cuda":
        model = model.half()
    tokenizer = open_clip.get_tokenizer(model_name)
    return model, preprocess, tokenizer


def cmd_embed(a):
    device = "cuda" if torch.cuda.is_available() and not a.cpu else "cpu"
    model, preprocess, _ = load(a.model, a.pretrained, device)
    rows = ready_previews()
    if a.ids:
        wanted = set(json.loads(Path(a.ids).read_text()))
        rows = [r for r in rows if r[0] in wanted]
    if a.limit:
        rows = rows[: a.limit]
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    loader = torch.utils.data.DataLoader(
        Previews(rows, preprocess), batch_size=a.batch, num_workers=a.workers, collate_fn=collate
    )
    feats, ids, failed = [], [], []
    start = time.time()
    done = 0
    with torch.no_grad():
        for x, idx, bad in loader:
            failed += [rows[i][0] for i in bad]
            if x is not None:
                x = x.to(device)
                if device == "cuda":
                    x = x.half()
                f = model.encode_image(x)
                f = f / f.norm(dim=-1, keepdim=True)
                feats.append(f.float().cpu().numpy().astype(np.float16))
                ids += [rows[i][0] for i in idx]
            done += len(idx) + len(bad)
            if done % (a.batch * 50) < a.batch:
                rate = done / (time.time() - start)
                print(f"{done}/{len(rows)} {rate:.1f} img/s", flush=True)
    elapsed = time.time() - start
    np.save(out / "emb.npy", np.concatenate(feats))
    (out / "ids.json").write_text(json.dumps(ids))
    meta = {
        "model": a.model,
        "pretrained": a.pretrained,
        "device": device,
        "images": len(ids),
        "failed": failed,
        "seconds": elapsed,
        "img_per_s": len(ids) / elapsed,
    }
    (out / "meta.json").write_text(json.dumps(meta, indent=2))
    print(json.dumps({k: v for k, v in meta.items() if k != "failed"} | {"failed": len(failed)}))


def cmd_classify(a):
    emb_dir = Path(a.emb)
    meta = json.loads((emb_dir / "meta.json").read_text())
    device = "cuda" if torch.cuda.is_available() else "cpu"
    model, _, tokenizer = load(meta["model"], meta["pretrained"], device)
    labels = [l.strip() for l in Path(a.labels).read_text().splitlines() if l.strip() and not l.startswith("#")]
    prompts = [f"a photo of {l}." for l in labels]
    with torch.no_grad():
        t = model.encode_text(tokenizer(prompts).to(device))
        t = (t / t.norm(dim=-1, keepdim=True)).float().cpu().numpy()
    emb = np.load(emb_dir / "emb.npy").astype(np.float32)
    ids = json.loads((emb_dir / "ids.json").read_text())
    sims = emb @ t.T
    # SigLIP is trained with a sigmoid loss: logit_scale and logit_bias turn
    # a cosine into an independent per-label probability.
    scale = model.logit_scale.exp().item()
    bias = model.logit_bias.item() if getattr(model, "logit_bias", None) is not None else 0.0
    probs = 1 / (1 + np.exp(-(sims * scale + bias)))
    np.save(Path(a.out).with_suffix(".probs.npy"), probs.astype(np.float16))
    Path(a.out).write_text(json.dumps({"labels": labels, "ids": ids, "emb": str(emb_dir)}))
    order = np.argsort(-probs, axis=0)
    for j, l in enumerate(labels):
        n = int((probs[:, j] >= a.cutoff).sum())
        print(f"{l:40s} >= {a.cutoff}: {n:6d}  max {probs[order[0, j], j]:.3f}")


def cmd_sheet(a):
    """A local HTML contact sheet: the top images per label, with scores."""
    res = json.loads(Path(a.results).read_text())
    probs = np.load(Path(a.results).with_suffix(".probs.npy")).astype(np.float32)
    con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    thumbs = dict(con.execute("SELECT asset_id, thumbnail_path FROM previews WHERE status = 'ready'"))
    con.close()
    parts = [
        "<!doctype html><meta charset=utf-8><title>Contact sheet</title><style>"
        "body{font:13px system-ui;background:#111;color:#ddd;margin:16px}"
        "h2{margin:24px 0 6px}.g{display:flex;flex-wrap:wrap;gap:4px}"
        "figure{margin:0;width:160px}img{width:160px;height:110px;object-fit:cover}"
        "figcaption{font-size:11px;color:#999}</style>"
    ]
    for j, label in enumerate(res["labels"]):
        col = probs[:, j]
        order = np.argsort(-col)[: a.top]
        n = int((col >= a.cutoff).sum())
        parts.append(f"<h2>{label}</h2><div>{n} images at P &ge; {a.cutoff}</div><div class=g>")
        for i in order:
            aid = res["ids"][i]
            parts.append(
                f"<figure><img loading=lazy src='mochi-cache/{thumbs[aid]}'>"
                f"<figcaption>{col[i]:.3f} {aid[:8]}</figcaption></figure>"
            )
        parts.append("</div>")
    Path(a.out).write_text("".join(parts))
    print(a.out)


def main():
    p = argparse.ArgumentParser()
    s = p.add_subparsers(dest="cmd", required=True)
    e = s.add_parser("embed")
    e.add_argument("--model", required=True)
    e.add_argument("--pretrained", required=True)
    e.add_argument("--out", required=True)
    e.add_argument("--batch", type=int, default=64)
    e.add_argument("--workers", type=int, default=8)
    e.add_argument("--limit", type=int, default=0)
    e.add_argument("--cpu", action="store_true")
    e.add_argument("--ids", help="JSON list of asset IDs to embed instead of every preview")
    c = s.add_parser("classify")
    c.add_argument("--emb", required=True)
    c.add_argument("--labels", required=True)
    c.add_argument("--out", required=True)
    c.add_argument("--cutoff", type=float, default=0.5)
    h = s.add_parser("sheet")
    h.add_argument("--results", required=True)
    h.add_argument("--out", required=True)
    h.add_argument("--top", type=int, default=24)
    h.add_argument("--cutoff", type=float, default=0.5)
    a = p.parse_args()
    {"embed": cmd_embed, "classify": cmd_classify, "sheet": cmd_sheet}[a.cmd](a)


if __name__ == "__main__":
    main()

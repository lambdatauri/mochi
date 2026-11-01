#!/usr/bin/env python3
"""ONNX Runtime gate 1 for the animal pack (ADR 0029, plan §6.7).

The animal pack runs a detector on candidate images and names each animal
crop with BioCLIP 2. This gate exports both to ONNX, checks that ONNX
Runtime reproduces PyTorch, and times them on CPU at fixed thread counts.

- Detector: MegaDetector v6 MDV6-apa-rtdetr-c (Apache-2.0 per the
  MegaDetector model zoo; RT-DETRv2, so no NMS and the post-processing is
  inside the exported graph). The weights come from the PyTorch-Wildlife
  Zenodo record and are checked against a pinned SHA-256. Only the
  vendored, Apache-2.0 `rtdetrv2_pytorch` source is used, fetched from
  microsoft/Biodiversity at a pinned commit, so no AGPL package
  (ultralytics, yolov5) is installed.
- Classifier: the BioCLIP 2 image encoder (imageomics/bioclip-2, MIT) at a
  pinned Hugging Face revision. Naming is a dot product with a fixed table
  of species text embeddings, so only the image encoder runs per crop.

Test images are scikit-image's bundled sample photographs (a cat and a
person among them), re-encoded as 1536 px WebP like Mochi previews.

  python animal_onnx_gate.py --work DIR --out results.json [--images 40] [--threads 4 8]
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

import numpy as np

from vision_onnx_gate import machine, previews, session

BIODIVERSITY = "https://github.com/microsoft/Biodiversity.git"
BIODIVERSITY_COMMIT = "d3e0a0697167bb859a6f1c97b2e81344ff86c28a"
RTDETR_DIR = "PytorchWildlife/models/detection/rtdetr_apache/rtdetrv2_pytorch"
RTDETR_CONFIG = "configs/rtdetrv2/rtdetrv2_r18vd_120e_megadetector.yml"
DETECTOR_URL = "https://zenodo.org/records/15398270/files/MDV6-apa-rtdetr-c.pth?download=1"
DETECTOR_SHA256 = "4814cdbc9a0dbf20e4b04495f060176d8340b00d182fc98ce808a4d14a2a6fce"
DETECTOR_SIZE = 640
CLASSES = {0: "animal", 1: "person", 2: "vehicle"}
BIOCLIP_REPO = "imageomics/bioclip-2"
BIOCLIP_REVISION = "2957b322090f9cb17ae72c71981c7218a28d81e0"
# Detections the parity check compares, as the product would keep them.
MIN_SCORE = 0.2


def fetch_detector(work: Path) -> tuple[Path, Path]:
    """The pinned RT-DETRv2 source and detector weights, fetched once."""
    src = work / "biodiversity"
    if not (src / RTDETR_DIR).is_dir():
        subprocess.run(["git", "clone", "-q", "--filter=blob:none", "--no-checkout", BIODIVERSITY, str(src)], check=True)
        subprocess.run(["git", "-C", str(src), "sparse-checkout", "set", RTDETR_DIR], check=True)
    subprocess.run(["git", "-C", str(src), "checkout", "-q", BIODIVERSITY_COMMIT], check=True)
    weights = work / "MDV6-apa-rtdetr-c.pth"
    if not weights.exists():
        tmp = weights.with_suffix(".part")
        urllib.request.urlretrieve(DETECTOR_URL, tmp)
        tmp.rename(weights)
    digest = hashlib.sha256(weights.read_bytes()).hexdigest()
    if digest != DETECTOR_SHA256:
        raise SystemExit(f"{weights} does not match its pinned SHA-256: {digest}")
    return src / RTDETR_DIR, weights


def load_detector(rtdetr: Path, weights: Path):
    """MDV6-apa-rtdetr-c as PyTorch-Wildlife builds it, in deploy mode:
    (images 0..1 at 640 px, original sizes) -> (labels, boxes xyxy, scores)."""
    import torch

    sys.path.insert(0, str(rtdetr))
    # The training config imports TensorBoard's writer for logging, which
    # inference never uses: stand in an empty module instead of installing it.
    import types

    board = types.ModuleType("torch.utils.tensorboard")
    board.SummaryWriter = object
    sys.modules.setdefault("torch.utils.tensorboard", board)
    from src.core import YAMLConfig

    # The backbone's ImageNet weights are replaced by the checkpoint.
    cfg = YAMLConfig(str(rtdetr / RTDETR_CONFIG), PResNet={"pretrained": False})
    # Tensors and plain containers only: the checkpoint is never unpickled
    # as arbitrary objects.
    checkpoint = torch.load(weights, map_location="cpu", weights_only=True)
    state = checkpoint["ema"]["module"] if "ema" in checkpoint else checkpoint["model"]
    cfg.model.load_state_dict(state)

    class Detector(torch.nn.Module):
        def __init__(self):
            super().__init__()
            self.model = cfg.model.deploy()
            self.postprocessor = cfg.postprocessor.deploy()

        def forward(self, images, orig_target_sizes):
            return self.postprocessor(self.model(images), orig_target_sizes)

    return Detector().eval()


def detector_input(im) -> tuple[np.ndarray, np.ndarray]:
    """PyTorch-Wildlife's transform: squash to 640x640 (bilinear), scale to 0..1."""
    from PIL import Image

    x = np.asarray(im.resize((DETECTOR_SIZE, DETECTOR_SIZE), Image.Resampling.BILINEAR), dtype=np.float32) / 255
    return x.transpose(2, 0, 1)[None], np.array([[im.width, im.height]], dtype=np.int64)


def kept(labels, boxes, scores) -> list[dict]:
    return [
        {"class": CLASSES.get(int(l), str(int(l))), "score": float(s), "box": [float(v) for v in b]}
        for l, b, s in zip(labels[0], boxes[0], scores[0])
        if s >= MIN_SCORE
    ]


def iou(a, b) -> float:
    ix = max(0.0, min(a[2], b[2]) - max(a[0], b[0]))
    iy = max(0.0, min(a[3], b[3]) - max(a[1], b[1]))
    inter = ix * iy
    union = (a[2] - a[0]) * (a[3] - a[1]) + (b[2] - b[0]) * (b[3] - b[1]) - inter
    return inter / union if union > 0 else 1.0


def compare(ref: list[dict], got: list[dict]) -> dict:
    """Match each PyTorch detection to the best same-class ONNX one."""
    worst_iou, worst_score, unmatched = 1.0, 0.0, 0
    for r in ref:
        same = [g for g in got if g["class"] == r["class"]]
        if not same:
            unmatched += 1
            continue
        best = max(same, key=lambda g: iou(r["box"], g["box"]))
        worst_iou = min(worst_iou, iou(r["box"], best["box"]))
        worst_score = max(worst_score, abs(r["score"] - best["score"]))
    return {"iou_min": round(worst_iou, 4), "score_abs_diff_max": round(worst_score, 4),
            "unmatched": unmatched, "count_torch": len(ref), "count_onnx": len(got)}


def crop(im, box: list[float], pad: float = 0.1):
    """The experiment's crop: the box grown by 10% each side, clamped."""
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    return im.crop((int(max(0, x0 - pad * w)), int(max(0, y0 - pad * h)),
                    int(min(im.width, x1 + pad * w)), int(min(im.height, y1 + pad * h))))


def load_bioclip():
    """The pinned BioCLIP 2 model and its preprocessing, in eval mode."""
    import open_clip
    from huggingface_hub import snapshot_download

    path = snapshot_download(BIOCLIP_REPO, revision=BIOCLIP_REVISION, allow_patterns=["open_clip_*"])
    model, _, preprocess = open_clip.create_model_and_transforms(f"local-dir:{path}")
    return model.eval(), preprocess


def export_detector(detector, sample, path: Path) -> None:
    """(images N×3×640×640 in 0..1, orig_target_sizes N×2 as width, height)
    -> (labels N×300, boxes N×300×4 xyxy in original pixels, scores N×300)."""
    import torch

    x, sizes = detector_input(sample)
    torch.onnx.export(
        detector, (torch.from_numpy(x), torch.from_numpy(sizes)), path,
        input_names=["images", "orig_target_sizes"], output_names=["labels", "boxes", "scores"],
        dynamic_axes={"images": {0: "N"}, "orig_target_sizes": {0: "N"}}, opset_version=17, dynamo=False,
    )


def export_bioclip(model, path: Path) -> None:
    """pixels N×3×224×224 (open_clip preprocessing) -> L2-normalized N×768."""
    import torch

    class Encoder(torch.nn.Module):
        def __init__(self, m):
            super().__init__()
            self.m = m

        def forward(self, x):
            f = self.m.encode_image(x)
            return f / f.norm(dim=-1, keepdim=True)

    size = model.visual.image_size
    size = size[0] if isinstance(size, (tuple, list)) else size
    torch.onnx.export(
        Encoder(model), (torch.randn(1, 3, size, size),), path,
        input_names=["pixels"], output_names=["embedding"],
        dynamic_axes={"pixels": {0: "batch"}, "embedding": {0: "batch"}}, opset_version=17, dynamo=False,
    )


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--work", required=True, help="cache for the pinned source and weights")
    p.add_argument("--out", required=True)
    p.add_argument("--images", type=int, default=int(os.environ.get("GATE_IMAGES") or 40))
    p.add_argument("--threads", type=int, nargs="+", default=[4, 8])
    a = p.parse_args()

    os.environ.setdefault("CUDA_VISIBLE_DEVICES", "")
    import onnxruntime as ort
    import open_clip
    import torch
    from PIL import Image

    work = Path(a.work)
    work.mkdir(parents=True, exist_ok=True)
    rtdetr, weights = fetch_detector(work)
    detector = load_detector(rtdetr, weights)
    bioclip, preprocess = load_bioclip()

    images = previews(a.images)
    decoded = [Image.open(io.BytesIO(b)).convert("RGB") for b in images]
    distinct = decoded[: min(len(decoded), 8)]
    report = {"detector": {"weights": DETECTOR_URL, "sha256": DETECTOR_SHA256, "source": f"{BIODIVERSITY}@{BIODIVERSITY_COMMIT}"},
              "classifier": {"model": BIOCLIP_REPO, "revision": BIOCLIP_REVISION},
              "machine": machine(),
              "versions": {"torch": torch.__version__, "onnxruntime": ort.__version__, "open_clip": open_clip.__version__}}

    det_onnx, cls_onnx = work / "detector.onnx", work / "bioclip2-image.onnx"
    export_detector(detector, distinct[0], det_onnx)
    export_bioclip(bioclip, cls_onnx)
    report["onnx_mb"] = {f.name: round(sum(g.stat().st_size for g in work.glob(f.name + "*")) / 1e6, 1)
                         for f in (det_onnx, cls_onnx)}

    # Parity, detector: every kept PyTorch box has a same-class ONNX box.
    det = session(det_onnx, 4)
    per_image, crops = [], []
    for n, im in enumerate(distinct):
        x, sizes = detector_input(im)
        with torch.inference_mode():
            ref = kept(*(t.numpy() for t in detector(torch.from_numpy(x), torch.from_numpy(sizes))))
        got = kept(*det.run(None, {"images": x, "orig_target_sizes": sizes}))
        per_image.append({"image": n, "torch": [(d["class"], round(d["score"], 3)) for d in ref]} | compare(ref, got))
        crops += [crop(im, d["box"]) for d in ref if d["class"] == "animal"]
    report["detector_parity"] = {
        "iou_min": min(r["iou_min"] for r in per_image),
        "score_abs_diff_max": max(r["score_abs_diff_max"] for r in per_image),
        "unmatched": sum(r["unmatched"] for r in per_image),
        "images": per_image,
    }

    # Parity, classifier: cosine between PyTorch and ONNX crop embeddings.
    # Whole images join the animal crops so the check covers varied content.
    pixels = np.stack([preprocess(im).numpy() for im in crops + distinct])
    with torch.inference_mode():
        ref = bioclip.encode_image(torch.from_numpy(pixels))
        ref = (ref / ref.norm(dim=-1, keepdim=True)).numpy()
    got = session(cls_onnx, 4).run(None, {"pixels": pixels})[0]
    report["classifier_parity"] = {"inputs": len(pixels), "animal_crops": len(crops),
                                   "cosine_min": round(float((ref * got).sum(1).min()), 5)}

    # CPU time per image (detector, decode + preprocess + forward) and per
    # crop (classifier, preprocess + forward), one at a time as the worker runs.
    timing = []
    for threads in a.threads:
        det = session(det_onnx, threads)
        cls = session(cls_onnx, threads)
        det.run(None, dict(zip(("images", "orig_target_sizes"), detector_input(decoded[0]))))
        start = time.perf_counter()
        for b in images:
            im = Image.open(io.BytesIO(b)).convert("RGB")
            x, sizes = detector_input(im)
            det.run(None, {"images": x, "orig_target_sizes": sizes})
        det_ms = 1000 * (time.perf_counter() - start) / len(images)
        sample = (crops or distinct) * (len(images) // max(1, len(crops or distinct)) + 1)
        sample = sample[: len(images)]
        cls.run(None, {"pixels": preprocess(sample[0]).numpy()[None]})
        start = time.perf_counter()
        for im in sample:
            cls.run(None, {"pixels": preprocess(im).numpy()[None]})
        cls_ms = 1000 * (time.perf_counter() - start) / len(sample)
        timing.append({"threads": threads, "detector_ms_per_image": round(det_ms, 1),
                       "classifier_ms_per_crop": round(cls_ms, 1)})
    report["timing"] = timing

    Path(a.out).write_text(json.dumps(report, indent=1))
    print(json.dumps(report, indent=1))


if __name__ == "__main__":
    main()

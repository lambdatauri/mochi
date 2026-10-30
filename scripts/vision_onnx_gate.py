#!/usr/bin/env python3
"""ONNX Runtime gate for the scene pack (ADR 0029, plan §6.7).

Exports the SigLIP 2 image and text encoders to ONNX, checks that ONNX
Runtime reproduces the PyTorch embeddings, and times decode + preprocess +
forward on CPU at fixed thread counts, in fp32 and dynamic int8.

Test images are scikit-image's bundled sample photographs, re-encoded as
1536 px WebP like Mochi previews, so no private photo is needed and the
gate runs the same on any machine.

  python vision_onnx_gate.py --out results.json [--images 100] [--threads 4 8]
"""

from __future__ import annotations

import argparse
import io
import json
import os
import platform
import tempfile
import time
from pathlib import Path

import numpy as np

MODEL = "ViT-B-16-SigLIP2-256"
PRETRAINED = "webli"
PROMPTS = ["a photo of a cat.", "a photo of an astronaut.", "a photo of the northern lights."]
SAMPLES = ["astronaut", "chelsea", "coffee", "rocket", "cat", "immunohistochemistry", "retina", "colorwheel"]


def machine() -> dict:
    import psutil

    cpu = platform.processor()
    if platform.system() == "Linux":
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    elif platform.system() == "Windows":
        import winreg

        key = winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        cpu = winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
    return {
        "os": f"{platform.system()} {platform.release()} {platform.version()}",
        "arch": platform.machine(),
        "cpu": cpu,
        "physical_cores": psutil.cpu_count(logical=False),
        "logical_cpus": psutil.cpu_count(logical=True),
        "ram_gb": round(psutil.virtual_memory().total / 2**30, 1),
        "python": platform.python_version(),
    }


def previews(n: int) -> list[bytes]:
    """`n` WebP previews cycled from the sample photos, at Mochi's 1536 px."""
    from PIL import Image
    from skimage import data

    out = []
    for name in SAMPLES:
        arr = getattr(data, name)()
        im = Image.fromarray(arr).convert("RGB")
        scale = 1536 / max(im.size)
        im = im.resize((round(im.width * scale), round(im.height * scale)), Image.Resampling.LANCZOS)
        buf = io.BytesIO()
        im.save(buf, "WEBP", quality=80)
        out.append(buf.getvalue())
    return [out[i % len(out)] for i in range(n)]


def export(model, tokenizer, workdir: Path) -> tuple[Path, Path]:
    import torch

    class Image(torch.nn.Module):
        def __init__(self, m):
            super().__init__()
            self.m = m

        def forward(self, x):
            f = self.m.encode_image(x)
            return f / f.norm(dim=-1, keepdim=True)

    class Text(torch.nn.Module):
        def __init__(self, m):
            super().__init__()
            self.m = m

        def forward(self, t):
            f = self.m.encode_text(t)
            return f / f.norm(dim=-1, keepdim=True)

    size = model.visual.image_size
    size = size[0] if isinstance(size, (tuple, list)) else size
    image_path, text_path = workdir / "image.onnx", workdir / "text.onnx"
    torch.onnx.export(
        Image(model), (torch.randn(1, 3, size, size),), image_path,
        input_names=["pixels"], output_names=["embedding"],
        dynamic_axes={"pixels": {0: "batch"}, "embedding": {0: "batch"}}, opset_version=17, dynamo=False,
    )
    torch.onnx.export(
        Text(model), (tokenizer(PROMPTS[:1]),), text_path,
        input_names=["tokens"], output_names=["embedding"],
        dynamic_axes={"tokens": {0: "batch"}, "embedding": {0: "batch"}}, opset_version=17, dynamo=False,
    )
    return image_path, text_path


def quantize(src: Path) -> Path:
    from onnxruntime.quantization import QuantType, quantize_dynamic

    dst = src.with_name(src.stem + ".int8.onnx")
    quantize_dynamic(str(src), str(dst), weight_type=QuantType.QInt8)
    return dst


def session(path: Path, threads: int):
    import onnxruntime as ort

    opts = ort.SessionOptions()
    opts.intra_op_num_threads = threads
    opts.inter_op_num_threads = 1
    opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    return ort.InferenceSession(str(path), opts, providers=["CPUExecutionProvider"])


def timed(run, images: list[bytes], preprocess, batch: int) -> dict:
    from PIL import Image

    decode = prep = fwd = 0.0
    run(np.stack([preprocess(Image.open(io.BytesIO(images[0])).convert("RGB")).numpy()]))  # warm-up
    for i in range(0, len(images), batch):
        xs = []
        for b in images[i : i + batch]:
            t0 = time.perf_counter()
            im = Image.open(io.BytesIO(b)).convert("RGB")
            t1 = time.perf_counter()
            xs.append(preprocess(im).numpy())
            decode += t1 - t0
            prep += time.perf_counter() - t1
        t0 = time.perf_counter()
        run(np.stack(xs))
        fwd += time.perf_counter() - t0
    n = len(images)
    total = decode + prep + fwd
    return {
        "ms_decode": round(1000 * decode / n, 1),
        "ms_prep": round(1000 * prep / n, 1),
        "ms_forward": round(1000 * fwd / n, 1),
        "ms_total": round(1000 * total / n, 1),
        "img_per_s": round(n / total, 2),
    }


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--out", required=True)
    p.add_argument("--images", type=int, default=int(os.environ.get("GATE_IMAGES") or 100))
    p.add_argument("--threads", type=int, nargs="+", default=[4, 8])
    p.add_argument("--batch", type=int, default=8)
    a = p.parse_args()

    os.environ.setdefault("CUDA_VISIBLE_DEVICES", "")
    import onnxruntime as ort
    import open_clip
    import torch
    from PIL import Image

    model, _, preprocess = open_clip.create_model_and_transforms(MODEL, pretrained=PRETRAINED)
    model.eval()
    tokenizer = open_clip.get_tokenizer(MODEL)
    images = previews(a.images)
    report = {"model": MODEL, "pretrained": PRETRAINED, "machine": machine(),
              "versions": {"torch": torch.__version__, "onnxruntime": ort.__version__,
                           "open_clip": open_clip.__version__}}

    with tempfile.TemporaryDirectory() as tmp:
        image_onnx, text_onnx = export(model, tokenizer, Path(tmp))
        image_int8, text_int8 = quantize(image_onnx), quantize(text_onnx)
        report["onnx_mb"] = {f.name: round(f.stat().st_size / 1e6, 1)
                             for f in (image_onnx, text_onnx, image_int8, text_int8)}

        # Parity: ONNX fp32 and int8 against PyTorch on every distinct sample.
        distinct = np.stack([preprocess(Image.open(io.BytesIO(b)).convert("RGB")).numpy()
                             for b in images[: len(SAMPLES)]])
        tokens = tokenizer(PROMPTS).numpy()
        with torch.inference_mode():
            ref_i = model.encode_image(torch.from_numpy(distinct))
            ref_i = (ref_i / ref_i.norm(dim=-1, keepdim=True)).numpy()
            ref_t = model.encode_text(torch.from_numpy(tokens))
            ref_t = (ref_t / ref_t.norm(dim=-1, keepdim=True)).numpy()
        scale, bias = model.logit_scale.exp().item(), model.logit_bias.item()
        ref_p = 1 / (1 + np.exp(-(ref_i @ ref_t.T * scale + bias)))
        parity = {}
        for label, ip, tp in (("fp32", image_onnx, text_onnx), ("int8", image_int8, text_int8)):
            oi = session(ip, 4).run(None, {"pixels": distinct})[0]
            ot = session(tp, 4).run(None, {"tokens": tokens})[0]
            op = 1 / (1 + np.exp(-(oi @ ot.T * scale + bias)))
            parity[label] = {
                "image_cosine_min": round(float((oi * ref_i).sum(1).min()), 5),
                "text_cosine_min": round(float((ot * ref_t).sum(1).min()), 5),
                "prob_abs_diff_max": round(float(np.abs(op - ref_p).max()), 5),
                "top_label_agrees": bool((op.argmax(1) == ref_p.argmax(1)).all()),
            }
        report["parity"] = parity

        timing = []
        for threads in a.threads:
            torch.set_num_threads(threads)
            with torch.inference_mode():
                timing.append({"runtime": "torch-fp32", "threads": threads} | timed(
                    lambda x: model.encode_image(torch.from_numpy(x)), images, preprocess, a.batch))
            for label, path in (("onnx-fp32", image_onnx), ("onnx-int8", image_int8)):
                s = session(path, threads)
                timing.append({"runtime": label, "threads": threads} | timed(
                    lambda x, s=s: s.run(None, {"pixels": x}), images, preprocess, a.batch))
        report["timing"] = timing

    Path(a.out).write_text(json.dumps(report, indent=1))
    print(json.dumps(report, indent=1))


if __name__ == "__main__":
    main()

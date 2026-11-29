#!/usr/bin/env python3
"""Build the animal pack's artifacts (ADR 0029, plan §6.7).

  detector.onnx          MegaDetector v6 MDV6-apa-rtdetr-c, as gate 1 exports it
  bioclip2-image.onnx    BioCLIP 2 image encoder with half-precision weights:
                         every large weight is stored as fp16 and cast to
                         fp32 when the session loads, so the file is half
                         the size and the arithmetic stays fp32
  species-v1.json        the trimmed species table's names and logit scale
  species-v1.f16         its text embeddings, N x 768 little-endian halves
  manifest.json          size and SHA-256 of each file

The species table comes from TreeOfLife-200M's precomputed BioCLIP 2 text
embeddings at a pinned revision, trimmed to animals people photograph (see
`keep`). `--check` validates the result against PyTorch and, with
`--crops`, against earlier full-table predictions on the owner's crops;
only aggregate numbers are reported.

  python build_animal_pack.py --work DIR --out DIR [--check] [--crops a.json b.json]
  python build_animal_pack.py --work DIR --out DIR --fixture mochi-core/tests/fixtures/animals
"""

from __future__ import annotations

import argparse
import collections
import hashlib
import io
import json
import os
import time
from pathlib import Path

import numpy as np

from animal_onnx_gate import (
    crop, detector_input, export_bioclip, export_detector, fetch_detector, load_bioclip, load_detector,
)
from vision_onnx_gate import machine, previews, session

TOL_REPO = "imageomics/TreeOfLife-200M"
TOL_REVISION = "5f2dc493b3dc0e544438a04038ab15faa646b749"
TABLE_VERSION = 1
BROAD_NAMES = Path(__file__).resolve().parent.parent / "mochi-core/src/animals/broad-names-v1.json"
CURATION = Path(__file__).resolve().parent.parent / "mochi-core/src/animals/species-curation-v1.json"
# Must match mochi-core::animals.
SPECIES_MIN = 0.5
BROAD_MIN = 0.5

# Kept whole: vertebrates are what wildlife, zoo, and pet photos show.
VERTEBRATE_CLASSES = {
    "Aves", "Mammalia", "Squamata", "Amphibia", "Testudines", "Crocodylia", "Sphenodontia",
    "Elasmobranchii", "Holocephali", "Coelacanthi", "Dipneusti", "Petromyzonti", "Myxini", "Actinopterygii",
}
# Too small to photograph without a microscope.
SMALL_CLASSES = {
    "Collembola", "Copepoda", "Ostracoda", "Maxillopoda", "Eurotatoria", "Chromadorea", "Enoplea",
    "Gymnolaemata", "Stenolaemata", "Branchiopoda", "Monogenea", "Trematoda", "Cestoda", "Tardigrada",
}
SMALL_ORDERS = {"Trombidiformes", "Sarcoptiformes", "Mesostigmata", "Ixodida", "Opilioacarida", "Holothyrida"}


def keep(taxon: list[str], common: str) -> bool:
    """Animals only, without microscopic groups. Every listed vertebrate is
    kept; other animals only when they have a common name, which marks the
    species people notice and photograph (and drops most fossils)."""
    kingdom, phylum, klass, order = taxon[:4]
    if kingdom != "Animalia" or klass in SMALL_CLASSES or order in SMALL_ORDERS:
        return False
    if phylum == "Chordata" and klass in VERTEBRATE_CLASSES:
        return True
    return bool(common.strip())


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def half_weights(src: Path, dst: Path, min_elements: int = 1024) -> None:
    """Store every float initializer of at least `min_elements` as fp16,
    restored by a Cast to fp32 that ONNX Runtime folds at load time."""
    import onnx
    from onnx import TensorProto, helper, numpy_helper

    model = onnx.load(str(src))
    graph = model.graph
    casts, initializers = [], []
    for init in graph.initializer:
        if init.data_type == TensorProto.FLOAT and int(np.prod(init.dims)) >= min_elements:
            half = numpy_helper.from_array(numpy_helper.to_array(init).astype(np.float16), init.name + "__f16")
            initializers.append(half)
            casts.append(helper.make_node("Cast", [half.name], [init.name], to=TensorProto.FLOAT,
                                          name=init.name + "__cast"))
        else:
            initializers.append(init)
    del graph.initializer[:]
    graph.initializer.extend(initializers)
    nodes = list(graph.node)
    del graph.node[:]
    graph.node.extend(casts + nodes)
    onnx.checker.check_model(model)
    onnx.save(model, str(dst))


def species_table() -> tuple[list[list[str]], np.ndarray, dict]:
    """Download the pinned TreeOfLife-200M table, trim it, and write it."""
    from huggingface_hub import hf_hub_download

    def fetch(name: str) -> Path:
        return Path(hf_hub_download(TOL_REPO, f"embeddings/{name}", repo_type="dataset", revision=TOL_REVISION))

    names = json.loads(fetch("txt_emb_species.json").read_text(encoding="utf-8"))
    vectors = np.load(fetch("txt_emb_species.npy"), mmap_mode="r")  # dims x N
    rows = [i for i, (taxon, common) in enumerate(names) if keep(taxon, common)]
    kept = np.ascontiguousarray(vectors[:, rows].T, dtype=np.float32)
    norms = np.linalg.norm(kept, axis=1)
    kept /= norms[:, None]
    taxa = [list(names[i][0]) + [names[i][1].strip()] for i in rows]
    stats = {
        "source": f"{TOL_REPO}@{TOL_REVISION}",
        "species_in_source": len(names),
        "species_kept": len(rows),
        "source_norm_min": round(float(norms.min()), 5),
        "source_norm_max": round(float(norms.max()), 5),
        "kept_by_class": dict(collections.Counter(t[2] or "(none)" for t in taxa).most_common(20)),
        "with_common_name": sum(1 for t in taxa if t[7]),
    }
    return taxa, kept, stats


def write_table(out: Path, taxa: list[list[str]], vectors: np.ndarray, logit_scale: float) -> None:
    (out / "species-v1.json").write_text(json.dumps({
        "version": TABLE_VERSION, "dims": int(vectors.shape[1]), "count": len(taxa),
        "logit_scale": logit_scale, "taxa": taxa,
    }, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    (out / "species-v1.f16").write_bytes(vectors.astype("<f2").tobytes())


class Groups:
    """Per rank, each row's lineage-prefix group, for summing probabilities."""

    def __init__(self, taxa: list[list[str]]):
        self.ids = {}
        for rank in (1, 2, 3, 4, 5):
            index: dict[tuple, int] = {}
            self.ids[rank] = np.array([index.setdefault(tuple(t[: rank + 1]), len(index)) for t in taxa])


def animal_tags(taxa: list[list[str]], groups: Groups, broad: dict[str, str], probs: np.ndarray) -> list[str]:
    """Reference for mochi-core::animals::animal_tags."""
    i = int(np.argmax(probs))
    top = taxa[i]
    tags = []
    if probs[i] >= SPECIES_MIN:
        tags.append((top[7] or f"{top[5]} {top[6]}").lower())
    for rank in (5, 4, 3, 2, 1):
        name = top[rank]
        if not name or name not in broad:
            continue
        ids = groups.ids[rank]
        mass = float(probs[ids == ids[i]].sum())
        tag = broad[name].lower()
        if mass >= BROAD_MIN and tag not in tags:
            tags.append(tag)
    return tags


def bioclip_input(im) -> np.ndarray:
    """pybioclip's TreeOfLife preprocessing, which the owner's reviewed
    names used: squash to 224x224 (bilinear, antialiased) and normalize with
    the OpenAI CLIP mean and deviation; no centre crop, so a non-square crop
    keeps the whole animal."""
    from torchvision import transforms

    transform = transforms.Compose([
        transforms.ToTensor(),
        transforms.Resize((224, 224), antialias=True),
        transforms.Normalize(mean=(0.48145466, 0.4578275, 0.40821073), std=(0.26862954, 0.26130258, 0.27577711)),
    ])
    return transform(im).numpy()


def curate(taxa: list[list[str]], vectors: np.ndarray, path: Path = CURATION):
    """Reference for mochi-core::animals::SpeciesTable::curated: returns the
    kept rows, their vectors, and (alias row, target row) merges, which
    `merged` applies to probabilities."""
    curation = json.loads(path.read_text(encoding="utf-8"))
    exclude = set(curation["exclude"])
    keep = [i for i, t in enumerate(taxa) if f"{t[5]} {t[6]}" not in exclude]
    kept = []
    for i in keep:
        t = list(taxa[i])
        t[7] = curation["names"].get(f"{t[5]} {t[6]}", t[7])
        kept.append(t)
    rows = {f"{t[5]} {t[6]}": i for i, t in enumerate(kept)}
    merges = [(rows[a], rows[b]) for a, b in curation["merge"].items() if a in rows and b in rows]
    return kept, vectors[keep], merges


def merged(probs: np.ndarray, merges) -> np.ndarray:
    probs = probs.copy()
    for alias, target in merges:
        probs[..., target] += probs[..., alias]
        probs[..., alias] = 0
    return probs


def softmax(logits: np.ndarray) -> np.ndarray:
    z = logits - logits.max(axis=-1, keepdims=True)
    e = np.exp(z)
    return e / e.sum(axis=-1, keepdims=True)


def check(out: Path, taxa, vectors, logit_scale, crops_files: list[str], threads: int) -> dict:
    import torch
    from PIL import Image

    bioclip, _ = load_bioclip()
    preprocess = bioclip_input
    encoder = session(out / "bioclip2-image.onnx", threads)
    detector = session(out / "detector.onnx", threads)
    broad = json.loads(BROAD_NAMES.read_text(encoding="utf-8"))
    groups = Groups(taxa)
    report = {}

    # Public samples: detector boxes, encoder parity on the animal crops.
    samples = [Image.open(io.BytesIO(b)).convert("RGB") for b in previews(8)]
    crops = []
    for im in samples:
        x, sizes = detector_input(im)
        labels, boxes, scores = detector.run(None, {"images": x, "orig_target_sizes": sizes})
        crops += [crop(im, list(map(float, b))) for l, b, s in zip(labels[0], boxes[0], scores[0])
                  if l == 0 and s >= 0.5]
    pixels = np.stack([preprocess(im) for im in crops + samples])
    with torch.inference_mode():
        ref = bioclip.encode_image(torch.from_numpy(pixels))
        ref = (ref / ref.norm(dim=-1, keepdim=True)).numpy()
    got = encoder.run(None, {"pixels": pixels})[0]
    sample_probs = softmax(logit_scale * got[: len(crops)] @ vectors.T)
    report["public_samples"] = {
        "fp16_vs_torch_cosine_min": round(float((ref * got).sum(1).min()), 5),
        "animal_crops": len(crops),
        "tags": [animal_tags(taxa, groups, broad, p) for p in sample_probs],
    }

    # Owner crops: the trimmed table with the fp16 encoder against the full
    # table's top species from the earlier experiment (PyTorch, GPU).
    if crops_files:
        jobs = []
        for f in crops_files:
            base = Path(f).resolve().parent
            for c in json.loads(Path(f).read_text())["crops"]:
                if c.get("species"):
                    jobs.append((base / c["crop"], c["species"][0]["taxon"], c["species"][0]["score"]))
        kept = {f"{t[5]} {t[6]}" for t in taxa}
        agree = agree_kept = in_kept = 0
        tag_counts, named, no_tag = collections.Counter(), 0, 0
        start = time.perf_counter()
        for path, ref_taxon, _ in jobs:
            e = encoder.run(None, {"pixels": preprocess(Image.open(path).convert("RGB"))[None]})[0][0]
            probs = softmax(logit_scale * (vectors @ e))
            top = taxa[int(np.argmax(probs))]
            same = f"{top[5]} {top[6]}" == ref_taxon
            agree += int(same)
            if ref_taxon in kept:
                in_kept += 1
                agree_kept += int(same)
            tags = animal_tags(taxa, groups, broad, probs)
            named += int(bool(tags) and probs.max() >= SPECIES_MIN)
            no_tag += int(not tags)
            tag_counts.update(tags[1:] if probs.max() >= SPECIES_MIN else tags)
        report["owner_crops"] = {
            "crops": len(jobs),
            "seconds_per_crop": round((time.perf_counter() - start) / max(1, len(jobs)), 3),
            "top_species_agrees_with_full_table": round(agree / max(1, len(jobs)), 4),
            "full_table_top_species_kept": in_kept,
            "agrees_when_kept": round(agree_kept / max(1, in_kept), 4),
            "named_to_species": named,
            "without_any_tag": no_tag,
            "broad_tags": dict(tag_counts.most_common(25)),
        }
    return report


def write_fixture(out: Path, fixture: Path, threads: int, rows_per_crop: int = 32) -> None:
    """A small table cut from the real one, with real crop embeddings and the
    tags this reference gives them, for mochi-core's Rust tests."""
    from PIL import Image

    meta = json.loads((out / "species-v1.json").read_text(encoding="utf-8"))
    taxa = meta["taxa"]
    vectors = np.frombuffer((out / "species-v1.f16").read_bytes(), dtype="<f2").reshape(len(taxa), -1).astype(np.float32)
    encoder = session(out / "bioclip2-image.onnx", threads)
    detector = session(out / "detector.onnx", threads)
    embeddings = []
    for im in (Image.open(io.BytesIO(b)).convert("RGB") for b in previews(8)):
        x, sizes = detector_input(im)
        labels, boxes, scores = detector.run(None, {"images": x, "orig_target_sizes": sizes})
        for l, b, s in zip(labels[0], boxes[0], scores[0]):
            if l == 0 and s >= 0.5:
                embeddings.append(encoder.run(None, {"pixels": bioclip_input(crop(im, list(map(float, b))))[None]})[0][0])
    rows = sorted({int(i) for e in embeddings for i in np.argsort(-(vectors @ e))[:rows_per_crop]})
    mini_taxa, mini = [taxa[i] for i in rows], vectors[rows]
    broad = json.loads(BROAD_NAMES.read_text(encoding="utf-8"))
    groups = Groups(mini_taxa)
    cases = []
    for e in embeddings:
        probs = softmax(meta["logit_scale"] * (mini @ e))
        cases.append({"embedding": [round(float(v), 7) for v in e],
                      "top": int(np.argmax(probs)), "top_probability": round(float(probs.max()), 5),
                      "tags": animal_tags(mini_taxa, groups, broad, probs)})
    fixture.mkdir(parents=True, exist_ok=True)
    write_table(fixture, mini_taxa, mini, meta["logit_scale"])
    (fixture / "cases.json").write_text(json.dumps(cases, separators=(",", ":")))
    print(f"fixture: {len(rows)} rows, {len(cases)} cases -> {fixture}")


def worker_reference(out: Path, images: Path, dest: Path, threads: int) -> None:
    """Expected detections for mochi-vision-worker's fixture previews, from
    this reference pipeline over the built files and the species curation."""
    from PIL import Image

    meta = json.loads((out / "species-v1.json").read_text(encoding="utf-8"))
    vectors = np.frombuffer((out / "species-v1.f16").read_bytes(), dtype="<f2").reshape(len(meta["taxa"]), -1).astype(np.float32)
    taxa, vectors, merges = curate(meta["taxa"], vectors)
    encoder = session(out / "bioclip2-image.onnx", threads)
    detector = session(out / "detector.onnx", threads)
    broad = json.loads(BROAD_NAMES.read_text(encoding="utf-8"))
    groups = Groups(taxa)
    expected = {}
    for path in sorted(images.glob("*.webp")):
        im = Image.open(path).convert("RGB")
        x, sizes = detector_input(im)
        labels, boxes, scores = detector.run(None, {"images": x, "orig_target_sizes": sizes})
        found = []
        for l, b, s in sorted(zip(labels[0], boxes[0], scores[0]), key=lambda t: -t[2]):
            if l != 0 or s < 0.5:
                continue
            box = [float(v) for v in b]
            e = encoder.run(None, {"pixels": bioclip_input(crop(im, box))[None]})[0][0]
            probs = merged(softmax(meta["logit_scale"] * (vectors @ e)), merges)
            top = taxa[int(np.argmax(probs))]
            found.append({
                "bbox": [box[0] / im.width, box[1] / im.height, box[2] / im.width, box[3] / im.height],
                "confidence": float(s),
                "top_species": f"{top[5]} {top[6]}",
                "top_probability": float(probs.max()),
                "tags": animal_tags(taxa, groups, broad, probs),
            })
        expected[path.stem] = found
    dest.write_text(json.dumps({"identity": "lambdatauri/mochi-models@animal-pack-v1", "curation": 1,
                                "images": expected}, indent=1))
    print(json.dumps(expected, indent=1))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--work", required=True, help="cache for the pinned detector source and weights")
    p.add_argument("--out", required=True)
    p.add_argument("--check", action="store_true")
    p.add_argument("--crops", nargs="*", default=[], help="earlier species JSON files to compare with")
    p.add_argument("--threads", type=int, default=8)
    p.add_argument("--fixture", help="write mochi-core's test fixture from an existing --out and stop")
    p.add_argument("--worker-reference", help="write mochi-vision-worker's expected detections and stop")
    a = p.parse_args()
    if a.worker_reference:
        fixtures = Path(__file__).resolve().parent.parent / "mochi-vision-worker/tests/fixtures"
        worker_reference(Path(a.out), fixtures, Path(a.worker_reference), a.threads)
        return
    if a.fixture:
        write_fixture(Path(a.out), Path(a.fixture), a.threads)
        return

    os.environ.setdefault("CUDA_VISIBLE_DEVICES", "")
    import torch

    work, out = Path(a.work), Path(a.out)
    work.mkdir(parents=True, exist_ok=True)
    out.mkdir(parents=True, exist_ok=True)

    detector = load_detector(*fetch_detector(work))
    from PIL import Image

    sample = Image.open(io.BytesIO(previews(1)[0])).convert("RGB")
    export_detector(detector, sample, out / "detector.onnx")
    bioclip, _ = load_bioclip()
    fp32 = work / "bioclip2-image.fp32.onnx"
    export_bioclip(bioclip, fp32)
    half_weights(fp32, out / "bioclip2-image.onnx")
    logit_scale = float(bioclip.logit_scale.exp().item())

    taxa, vectors, stats = species_table()
    write_table(out, taxa, vectors, logit_scale)
    files = ["detector.onnx", "bioclip2-image.onnx", "species-v1.json", "species-v1.f16"]
    manifest = {f: {"bytes": (out / f).stat().st_size, "sha256": sha256(out / f)} for f in files}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1))
    report = {"machine": machine(), "torch": torch.__version__, "logit_scale": logit_scale,
              "table": stats, "files": manifest}
    if a.check:
        vectors16 = vectors.astype(np.float16).astype(np.float32)
        report["check"] = check(out, taxa, vectors16, logit_scale, a.crops, a.threads)
    text = json.dumps(report, indent=1, ensure_ascii=False, default=lambda v: v.item())
    (out / "report.json").write_text(text)
    print(text)


if __name__ == "__main__":
    main()

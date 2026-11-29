"""Run a multimodal model feasibility gate against a local llama-server.

Used for Bonsai on the PrismML fork (ADR 0004) and for candidate models on
upstream llama.cpp. Both runtimes are released as flat Windows ZIPs.
"""

from __future__ import annotations

import argparse
import base64
import csv
import hashlib
import io
import json
import math
import os
from pathlib import Path
from pathlib import PurePosixPath
import platform
import re
import secrets
import socket
import statistics
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen


CATEGORIES = frozenset(
    "people animals nature landscape architecture interiors street travel events "
    "sports food product vehicles art-abstract documents other".split()
)
PROMPT_V1 = "loupe-photo-v1"
PROMPT_V2 = "loupe-photo-v2"
PROMPT_V3 = "loupe-photo-v3"
PROMPT_VERSION = PROMPT_V3
# Most tags each prompt version allows; v3 lowered it to stop padding.
MAX_TAGS = {PROMPT_V1: 20, PROMPT_V2: 20, PROMPT_V3: 12}
MODEL_ALIAS = "mochi-bonsai-gate"
SEED = 1234
MIN_GATE_IMAGES = 50
CATEGORY_DEFINITIONS = {
    "people": "people are a main subject",
    "animals": "animals are a main subject",
    "nature": "natural scenery, plants, sky, or stars",
    "landscape": "a wide outdoor view of land, water, or terrain",
    "architecture": "buildings or structures, including cityscapes",
    "interiors": "indoor rooms and spaces only, never an outdoor view",
    "street": "everyday life in a public street",
    "travel": "tourism, such as landmarks, luggage, or transport hubs",
    "events": "a gathering, ceremony, concert, or party",
    "sports": "athletic activity",
    "food": "food or drink as a main subject",
    "product": "an object photographed as a product",
    "vehicles": "cars, boats, aircraft, or other vehicles as a main subject",
    "art-abstract": "abstract patterns, light trails, or artwork",
    "documents": "text, paper, screens, or signs as a main subject",
    "other": "only when no other category applies",
}
assert set(CATEGORY_DEFINITIONS) == CATEGORIES
# v3 narrows `nature`, which v2 applied to every photo with sky in it.
CATEGORY_DEFINITIONS_V3 = CATEGORY_DEFINITIONS | {
    "nature": "natural scenery or plants; the sky counts only as the main subject",
}
PROMPTS = {
    PROMPT_V1: (
        "Describe the photograph in one or two objective sentences. Return only JSON with "
        "description, 5 to 20 lowercase searchable tags, and 1 to 3 categories. "
        "Use only these category IDs: " + ", ".join(sorted(CATEGORIES)) + ". "
        "Do not speculate about identity, location, or unseen events."
    ),
    PROMPT_V2: (
        "Describe the photograph in one or two objective sentences. Return only JSON with "
        "description, tags, and categories. Tags: 5 to 20 lowercase searchable tags, each "
        "naming one distinct thing, quality, or scene visible in the photograph; never repeat "
        "a concept with small wording changes, and never tag objects, people, equipment, or "
        "seasons that are not visible. Categories: 1 to 3 IDs that clearly apply, chosen from: "
        + "; ".join(f"{name} = {meaning}" for name, meaning in CATEGORY_DEFINITIONS.items())
        + ". Never combine other with another category. "
        "Do not speculate about identity, location, or unseen events."
    ),
    PROMPT_V3: (
        "Describe the photograph in one or two objective sentences. Return only JSON with "
        "description, tags, and categories. Tags: 5 to 12 lowercase searchable tags, each "
        "naming one distinct thing, quality, or scene visible in the photograph; never repeat "
        "a concept with small wording changes, and never tag objects, people, equipment, or "
        "seasons that are not visible. Name a species, celestial object, or season only when "
        "it is unmistakable. Categories: 1 to 3 IDs that clearly apply, chosen from: "
        + "; ".join(f"{name} = {meaning}" for name, meaning in CATEGORY_DEFINITIONS_V3.items())
        + ". Never combine other with another category. "
        "Do not speculate about identity, location, or unseen events."
    ),
}
PROMPT = PROMPTS[PROMPT_VERSION]
def schema_for(prompt_version: str) -> dict:
    return {
        "type": "object",
        "properties": {
            "description": {"type": "string"},
            "tags": {
                "type": "array",
                "items": {"type": "string"},
                "minItems": 5,
                "maxItems": MAX_TAGS[prompt_version],
            },
            "categories": {
                "type": "array",
                "items": {"type": "string", "enum": sorted(CATEGORIES)},
                "minItems": 1,
                "maxItems": 3,
            },
        },
        "required": ["description", "tags", "categories"],
        "additionalProperties": False,
    }


SCHEMA = schema_for(PROMPT_V1)


def normalize_result(
    content: str, prompt_version: str = PROMPT_V1
) -> tuple[dict | None, list[str]]:
    try:
        result = json.loads(content)
    except (TypeError, ValueError):
        return None, ["response is not JSON"]
    if not isinstance(result, dict) or set(result) != set(SCHEMA["required"]):
        return None, ["response must contain exactly description, tags, categories"]
    errors = []
    description = result["description"]
    if not isinstance(description, str) or not description.strip():
        errors.append("description is empty or not a string")
    tags = result["tags"]
    if not isinstance(tags, list) or any(not isinstance(tag, str) or not tag.strip() for tag in tags):
        errors.append("tags must be a list of non-empty strings")
        normalized_tags = []
    else:
        cleaned = (tag.strip().lower() for tag in tags)
        if prompt_version == PROMPT_V3:
            # Mochi stores words separated by spaces, as users type them.
            cleaned = (" ".join(tag.replace("_", " ").split()) for tag in cleaned)
        normalized_tags = list(dict.fromkeys(tag for tag in cleaned if tag))
        maximum = MAX_TAGS[prompt_version]
        if not 5 <= len(normalized_tags) <= maximum:
            errors.append(f"normalized tag count is outside 5..{maximum}")
    categories = result["categories"]
    if not isinstance(categories, list) or any(
        not isinstance(category, str) or category not in CATEGORIES for category in categories
    ):
        errors.append("categories contain unknown IDs or are not a list")
        normalized_categories = []
    else:
        normalized_categories = list(dict.fromkeys(categories))
        # v2 treats `other` as "nothing else applies", as Mochi will store it.
        if prompt_version != PROMPT_V1 and len(normalized_categories) > 1:
            normalized_categories = [c for c in normalized_categories if c != "other"]
        if not 1 <= len(normalized_categories) <= 3:
            errors.append("category count is outside 1..3")
    if errors:
        return None, errors
    return {
        "description": description.strip(),
        "tags": normalized_tags,
        "categories": normalized_categories,
    }, []


def validate_result(content: str, prompt_version: str = PROMPT_V1) -> list[str]:
    return normalize_result(content, prompt_version)[1]


def build_request(
    image: bytes, model: str = MODEL_ALIAS, prompt_version: str = PROMPT_V1
) -> dict:
    return {
        "model": model,
        "messages": [
            {"role": "system", "content": "Return only JSON. Do not include reasoning."},
            {
                "role": "user",
                "content": [
                    {"type": "text", "text": PROMPTS[prompt_version]},
                    {
                        "type": "image_url",
                        "image_url": {
                            "url": "data:image/jpeg;base64,"
                            + base64.b64encode(image).decode("ascii")
                        },
                    },
                ],
            },
        ],
        "response_format": {"type": "json_object", "schema": schema_for(prompt_version)},
        "temperature": 0.1,
        "seed": SEED,
        "max_tokens": 256,
        "chat_template_kwargs": {"enable_thinking": False},
        "stream": False,
    }


def http_json(url: str, token: str, payload: dict | None, timeout: int) -> dict:
    data = None if payload is None else json.dumps(payload).encode("utf-8")
    headers = {"Authorization": f"Bearer {token}"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    request = Request(url, data=data, headers=headers)
    with urlopen(request, timeout=timeout) as response:
        return json.load(response)


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def wait_ready(process: subprocess.Popen, base_url: str, token: str, timeout: int) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"llama-server exited during startup ({process.returncode})")
        try:
            if http_json(base_url + "/health", token, None, 2).get("status") == "ok":
                return
        except (HTTPError, URLError, TimeoutError, ValueError):
            pass
        time.sleep(1)
    raise TimeoutError("llama-server did not become ready")


# The PrismML fork logs "CLIP using <backend> backend"; upstream llama.cpp
# v1.0.0 logs "mtmd_backends: using <backend> backend".
VISION_BACKEND_LOG = r"(?:CLIP|mtmd_backends:) using {} backend"


def offload_evidence(log: str, backend: str) -> tuple[bool, str]:
    matches = re.findall(r"offloaded\s+(\d+)/(\d+)\s+layers\s+to\s+GPU", log, re.I)
    if not matches:
        return False, "startup log lacks GPU layer count"
    layers, total = map(int, matches[-1])
    loaded = "model loaded" in log
    if backend == "cpu":
        projector_cpu = bool(re.search(VISION_BACKEND_LOG.format("CPU"), log, re.I))
        return layers == 0 and projector_cpu and loaded, (
            f"GPU layers: {layers}/{total}; CPU vision: {projector_cpu}; model loaded: {loaded}"
        )
    projector_cuda = bool(re.search(VISION_BACKEND_LOG.format(r"CUDA\d+"), log, re.I))
    return layers > 0 and projector_cuda and loaded, (
        f"GPU layers: {layers}/{total}; CUDA vision: {projector_cuda}; model loaded: {loaded}"
    )


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def hardware_snapshot() -> dict:
    snapshot = {
        "os": platform.system(),
        "os_version": platform.version(),
        "architecture": platform.machine(),
        "cpu_model": cpu_model(),
        "logical_cores": os.cpu_count(),
        "total_ram_bytes": physical_memory_bytes(),
        "nvidia_gpus": [],
    }
    try:
        result = subprocess.run(
            [
                "nvidia-smi",
                "--query-gpu=name,driver_version,memory.total,compute_cap",
                "--format=csv,noheader,nounits",
            ],
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        )
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired):
        return snapshot
    for row in csv.reader(io.StringIO(result.stdout)):
        if len(row) == 4:
            snapshot["nvidia_gpus"].append(
                {
                    "name": row[0].strip(),
                    "driver_version": row[1].strip(),
                    "memory_mib": row[2].strip(),
                    "compute_capability": row[3].strip(),
                }
            )
    return snapshot


def cpu_model() -> str | None:
    # platform.processor() is empty on Linux; /proc/cpuinfo names the CPU.
    try:
        with open("/proc/cpuinfo", encoding="utf-8") as cpuinfo:
            for line in cpuinfo:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or None


def physical_memory_bytes() -> int | None:
    if platform.system() == "Windows":
        try:
            result = subprocess.run(
                ["powershell.exe", "-NoProfile", "-Command",
                 "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"],
                capture_output=True, text=True, timeout=15, check=True,
            )
            value = int(result.stdout.strip())
            return value if value > 0 else None
        except (OSError, ValueError, subprocess.CalledProcessError, subprocess.TimeoutExpired):
            return None
    try:
        value = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
        return value if value > 0 else None
    except (AttributeError, OSError, ValueError):
        return None


def percentile_nearest_rank(values: list[float], fraction: float) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    return ordered[math.ceil(fraction * len(ordered)) - 1]


def archive_members(path: Path, name: str) -> list[tuple[str, str, str]]:
    """List (file name, "file" or "link", SHA-256 or link target) for a runtime archive.

    Windows releases are flat ZIPs. Linux releases are tarballs holding one
    top-level folder of files and sibling symlinks; the folder is stripped.
    """
    members = []
    if path.suffix.lower() == ".zip":
        with zipfile.ZipFile(path) as archive:
            for member in archive.infolist():
                if member.is_dir():
                    continue
                parts = PurePosixPath(member.filename).parts
                if len(parts) != 1 or parts[0] in (".", "..") or "\\" in member.filename:
                    raise ValueError(f"unsafe archive member in {name}")
                digest = hashlib.sha256()
                with archive.open(member) as source:
                    for chunk in iter(lambda: source.read(1024 * 1024), b""):
                        digest.update(chunk)
                members.append((parts[0], "file", digest.hexdigest()))
        return members
    if not path.name.lower().endswith((".tar.gz", ".tgz")):
        raise ValueError(f"unsupported runtime archive type in {name}")
    with tarfile.open(path, "r:gz") as archive:
        tops = set()
        for member in archive.getmembers():
            parts = PurePosixPath(member.name).parts
            if not parts or any(part in (".", "..") for part in parts) or "\\" in member.name:
                raise ValueError(f"unsafe archive member in {name}")
            tops.add(parts[0])
            if member.isdir():
                if len(parts) != 1:
                    raise ValueError(f"nested folder in {name}")
                continue
            if len(parts) != 2:
                raise ValueError(f"unsafe archive member in {name}")
            if member.issym():
                if "/" in member.linkname or member.linkname in ("", ".", ".."):
                    raise ValueError(f"unsafe archive link in {name}")
                members.append((parts[1], "link", member.linkname))
            elif member.isfile():
                digest = hashlib.sha256()
                with archive.extractfile(member) as source:
                    for chunk in iter(lambda: source.read(1024 * 1024), b""):
                        digest.update(chunk)
                members.append((parts[1], "file", digest.hexdigest()))
            else:
                raise ValueError(f"unsupported archive member in {name}")
        if len(tops) != 1:
            raise ValueError(f"archive must hold one top-level folder: {name}")
    return members


def runtime_files(folder: Path) -> set[str]:
    """Names in the runtime folder that could be loaded or run."""
    names = set()
    for path in folder.iterdir():
        if path.is_dir() and not path.is_symlink():
            continue
        suffix = path.suffix.lower()
        if (suffix in (".dll", ".exe") or ".so" in path.name or path.is_symlink()
                or (os.name != "nt" and os.access(path, os.X_OK))):
            names.add(path.name)
    return names


def verify_artifacts(args: argparse.Namespace) -> dict:
    artifacts = {}
    for name in ("server", "model", "mmproj"):
        path = getattr(args, name)
        if not path.is_file():
            raise ValueError(f"required file missing: {path}")
        actual = sha256_file(path)
        if actual != getattr(args, name + "_sha256").lower():
            raise ValueError(f"{name} SHA-256 mismatch")
        artifacts[name] = {"sha256": actual, "bytes": path.stat().st_size}
    expected_files = set()
    archives = [("runtime_archive", args.runtime_archive, args.runtime_archive_sha256)]
    if args.backend == "cuda":
        archives.append(("cuda_runtime_archive", args.cuda_runtime_archive,
                         args.cuda_runtime_archive_sha256))
    for name, path, expected_hash in archives:
        if path is None or expected_hash is None or not path.is_file():
            raise ValueError(f"required archive missing: {name}")
        actual = sha256_file(path)
        if actual != expected_hash.lower():
            raise ValueError(f"{name} SHA-256 mismatch")
        for member_name, kind, expected in archive_members(path, name):
            if member_name in expected_files:
                raise ValueError(f"duplicate runtime file: {member_name}")
            expected_files.add(member_name)
            extracted = args.server.parent / member_name
            if kind == "link":
                if not extracted.is_symlink() or os.readlink(extracted) != expected:
                    raise ValueError(f"extracted runtime link mismatch: {member_name}")
                continue
            if not extracted.is_file() or extracted.is_symlink():
                raise ValueError(f"missing extracted runtime file: {member_name}")
            if sha256_file(extracted) != expected:
                raise ValueError(f"extracted runtime file mismatch: {member_name}")
        artifacts[name] = {"sha256": actual, "bytes": path.stat().st_size}
    # Every archive member was found above; archives also carry licence
    # files, so only require that nothing loadable comes from elsewhere.
    if runtime_files(args.server.parent) - expected_files:
        raise ValueError("runtime directory has unverified executables")
    return artifacts


def run(args: argparse.Namespace) -> tuple[dict, list[dict]]:
    images = sorted(args.images.glob("*.jpg")) + sorted(args.images.glob("*.jpeg"))
    if not images:
        raise ValueError("image directory must contain representative JPEG previews")
    artifacts = verify_artifacts(args)

    port = free_port()
    token = secrets.token_urlsafe(32)
    base_url = f"http://127.0.0.1:{port}"
    command = [
        str(args.server), "--model", str(args.model), "--mmproj", str(args.mmproj),
        "--alias", MODEL_ALIAS,
        "--host", "127.0.0.1", "--port", str(port), "--ctx-size", "8192",
        "--n-gpu-layers", "0" if args.backend == "cpu" else "99",
        "--image-max-tokens", str(args.image_max_tokens),
        "--log-verbosity", "4",
        "--parallel", "1",
    ]
    if args.backend == "cpu":
        command.append("--no-mmproj-offload")
    environment = os.environ.copy()
    environment["LLAMA_API_KEY"] = token
    cases = []
    reviews = []
    startup_seconds = None
    evidence = (False, "server did not start")
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8", errors="replace") as log:
        started = time.monotonic()
        process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, env=environment)
        try:
            wait_ready(process, base_url, token, args.startup_timeout)
            startup_seconds = round(time.monotonic() - started, 3)
            benchmark_started = time.monotonic()
            for index, path in enumerate(images, 1):
                image = path.read_bytes()
                if not image.startswith(b"\xff\xd8\xff"):
                    cases.append({"case": index, "valid": False, "errors": ["not a JPEG"]})
                    reviews.append({"case": index, "image": path.name, "response": None})
                    print(f"Completed case {index}/{len(images)}: valid=False", file=sys.stderr, flush=True)
                    continue
                request = build_request(image, prompt_version=args.prompt_version)
                before = time.monotonic()
                try:
                    attempts = 0
                    errors = ["no response"]
                    content = None
                    while attempts < 2 and errors:
                        attempts += 1
                        response = http_json(
                            base_url + "/v1/chat/completions", token, request, args.request_timeout
                        )
                        content = response["choices"][0]["message"]["content"]
                        normalized, errors = normalize_result(content, args.prompt_version)
                    elapsed = round(time.monotonic() - before, 3)
                    cases.append({"case": index, "seconds": elapsed, "attempts": attempts,
                                  "valid": not errors, "errors": errors})
                    # Review what Mochi would store; keep the raw output beside it.
                    shown = json.dumps(normalized) if normalized is not None else content
                    reviews.append({"case": index, "image": path.name, "response": shown,
                                    "raw_response": content})
                except (HTTPError, URLError, TimeoutError, KeyError, IndexError, TypeError, ValueError) as error:
                    cases.append({"case": index, "valid": False, "errors": [type(error).__name__]})
                    reviews.append({"case": index, "image": path.name, "response": None})
                print(f"Completed case {index}/{len(images)}: valid={cases[-1]['valid']}", file=sys.stderr, flush=True)
            benchmark_seconds = time.monotonic() - benchmark_started
            log.flush()
            log.seek(0)
            evidence = offload_evidence(log.read(), args.backend)
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()

    timings = [case["seconds"] for case in cases if "seconds" in case]
    successful = sum(case["valid"] for case in cases)
    sustained_rate = 3600 * successful / benchmark_seconds if benchmark_seconds else 0
    report = {
        "prompt_version": args.prompt_version,
        "hardware": hardware_snapshot(),
        "backend": args.backend,
        "runtime_commit": args.runtime_commit,
        "model_revision": args.model_revision,
        "artifacts": artifacts,
        "image_max_tokens": args.image_max_tokens,
        "image_count": len(images),
        "minimum_gate_images": MIN_GATE_IMAGES,
        "run_config": {
            "context_tokens": 8192,
            "gpu_layers_requested": 0 if args.backend == "cpu" else 99,
            "mmproj_offload": args.backend != "cpu",
            "parallel_slots": 1,
            "temperature": 0.1,
            "seed": SEED,
            "max_output_tokens": 256,
            "thinking_enabled": False,
            "server_log_verbosity": 4,
        },
        "startup_seconds": startup_seconds,
        "backend_observed": evidence[0],
        "backend_evidence": evidence[1],
        "cases": cases,
        "median_seconds": round(statistics.median(timings), 3) if timings else None,
        "p95_seconds": percentile_nearest_rank(timings, 0.95),
        "benchmark_seconds": round(benchmark_seconds, 3),
        "sustained_images_per_hour": round(sustained_rate, 2),
        "estimated_10000_images_hours": round(10000 / sustained_rate, 2) if sustained_rate else None,
        "passed": (
            len(images) >= MIN_GATE_IMAGES
            and evidence[0]
            and len(cases) == len(images)
            and all(case["valid"] for case in cases)
        ),
    }
    return report, reviews


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, required=True, help="llama-server executable (PrismML fork or upstream)")
    parser.add_argument("--model", type=Path, required=True, help="model GGUF")
    parser.add_argument("--mmproj", type=Path, required=True, help="matching vision projector GGUF")
    parser.add_argument("--server-sha256", required=True, help="expected SHA-256 of server executable")
    parser.add_argument("--runtime-archive", type=Path, required=True, help="runtime ZIP (Windows) or tarball (Linux) holding llama-server")
    parser.add_argument("--runtime-archive-sha256", required=True, help="publisher runtime ZIP SHA-256")
    parser.add_argument("--cuda-runtime-archive", type=Path, help="CUDA runtime library ZIP or tarball")
    parser.add_argument("--cuda-runtime-archive-sha256", help="publisher CUDA DLL ZIP SHA-256")
    parser.add_argument("--model-sha256", required=True, help="expected SHA-256 of model GGUF")
    parser.add_argument("--mmproj-sha256", required=True, help="expected SHA-256 of projector GGUF")
    parser.add_argument("--runtime-commit", required=True, help="llama.cpp source commit of the runtime")
    parser.add_argument("--model-revision", required=True, help="publisher model repository revision")
    parser.add_argument("--images", type=Path, required=True, help="directory of representative JPEG previews")
    parser.add_argument("--backend", choices=("cpu", "cuda"), required=True)
    parser.add_argument("--prompt-version", choices=sorted(PROMPTS), default=PROMPT_VERSION)
    parser.add_argument("--image-max-tokens", type=int, default=1024)
    parser.add_argument("--startup-timeout", type=int, default=300)
    parser.add_argument("--request-timeout", type=int, default=300)
    parser.add_argument("--output", type=Path, help="write JSON report; keep outside repository")
    parser.add_argument("--review-output", type=Path, help="write private image names and model responses for owner scoring")
    args = parser.parse_args()
    if args.image_max_tokens < 1 or args.startup_timeout < 1 or args.request_timeout < 1:
        parser.error("token and timeout values must be positive")
    if args.backend == "cuda" and (
        args.cuda_runtime_archive is None or args.cuda_runtime_archive_sha256 is None
    ):
        parser.error("CUDA requires its runtime DLL archive and SHA-256")
    for name in ("server_sha256", "model_sha256", "mmproj_sha256",
                 "runtime_archive_sha256", "cuda_runtime_archive_sha256"):
        value = getattr(args, name)
        if value is not None and not re.fullmatch(r"[0-9a-fA-F]{64}", value):
            parser.error(f"--{name.replace('_', '-')} must be a 64-digit SHA-256")
    for path in (args.output, args.review_output):
        if path is not None and path.exists():
            parser.error(f"refusing to overwrite an existing report: {path}")
    try:
        result, reviews = run(args)
    except (OSError, ValueError, RuntimeError, TimeoutError,
            zipfile.BadZipFile, tarfile.TarError) as error:
        print(f"Feasibility gate failed: {error}", file=sys.stderr)
        return 1
    report = json.dumps(result, indent=2)
    if args.output:
        args.output.write_text(report + "\n", encoding="utf-8")
    if args.review_output:
        args.review_output.write_text(json.dumps(reviews, indent=2) + "\n", encoding="utf-8")
    print(report)
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())

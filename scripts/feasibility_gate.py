"""Run the Bonsai multimodal feasibility gate against a local llama-server."""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import secrets
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen


CATEGORIES = frozenset(
    "people animals nature landscape architecture interiors street travel events "
    "sports food product vehicles art-abstract documents other".split()
)
PROMPT_VERSION = "loupe-photo-v1"
MODEL_ALIAS = "loupe-bonsai-gate"
SEED = 1234
PROMPT = (
    "Describe the photograph in one or two objective sentences. Return only JSON with "
    "description, 5 to 20 lowercase searchable tags, and 1 to 3 categories. "
    "Use only these category IDs: " + ", ".join(sorted(CATEGORIES)) + ". "
    "Do not speculate about identity, location, or unseen events."
)
SCHEMA = {
    "type": "object",
    "properties": {
        "description": {"type": "string"},
        "tags": {"type": "array", "items": {"type": "string"}, "minItems": 5, "maxItems": 20},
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


def validate_result(content: str) -> list[str]:
    try:
        result = json.loads(content)
    except (TypeError, ValueError):
        return ["response is not JSON"]
    if not isinstance(result, dict) or set(result) != set(SCHEMA["required"]):
        return ["response must contain exactly description, tags, categories"]
    errors = []
    description = result["description"]
    if not isinstance(description, str) or not description.strip():
        errors.append("description is empty or not a string")
    for key, low, high in (("tags", 5, 20), ("categories", 1, 3)):
        values = result[key]
        if not isinstance(values, list) or not low <= len(values) <= high:
            errors.append(f"{key} count is outside {low}..{high}")
            continue
        if any(not isinstance(value, str) or not value.strip() for value in values):
            errors.append(f"{key} contains an empty or non-string value")
            continue
        if len(set(values)) != len(values):
            errors.append(f"{key} contains duplicates")
        if key == "tags" and any(value != value.lower() for value in values):
            errors.append("tags are not lowercase")
        if key == "categories" and any(value not in CATEGORIES for value in values):
            errors.append("categories contain unknown IDs")
    return errors


def build_request(image: bytes, model: str = MODEL_ALIAS) -> dict:
    return {
        "model": model,
        "messages": [
            {"role": "system", "content": "Return only JSON. Do not include reasoning."},
            {
                "role": "user",
                "content": [
                    {"type": "text", "text": PROMPT},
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
        "response_format": {"type": "json_object", "schema": SCHEMA},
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


def offload_evidence(log: str, backend: str) -> tuple[bool, str]:
    matches = re.findall(r"offloaded\s+(\d+)/(\d+)\s+layers\s+to\s+GPU", log, re.I)
    if not matches:
        return False, "startup log lacks GPU layer count"
    layers, total = map(int, matches[-1])
    if backend == "cpu":
        return layers == 0, f"GPU layers: {layers}/{total}"
    cuda_seen = bool(re.search(r"CUDA[0-9]*\s*:\s*|ggml_cuda_init|CUDA backend", log, re.I))
    return layers > 0 and cuda_seen, f"GPU layers: {layers}/{total}; CUDA observed: {cuda_seen}"


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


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
    return artifacts


def run(args: argparse.Namespace) -> dict:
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
        "--parallel", "1",
    ]
    if args.backend == "cpu":
        command.append("--no-mmproj-offload")
    environment = os.environ.copy()
    environment["LLAMA_API_KEY"] = token
    cases = []
    startup_seconds = None
    evidence = (False, "server did not start")
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
        started = time.monotonic()
        process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, env=environment)
        try:
            wait_ready(process, base_url, token, args.startup_timeout)
            startup_seconds = round(time.monotonic() - started, 3)
            for index, path in enumerate(images, 1):
                image = path.read_bytes()
                if not image.startswith(b"\xff\xd8\xff"):
                    cases.append({"case": index, "valid": False, "errors": ["not a JPEG"]})
                    continue
                request = build_request(image)
                before = time.monotonic()
                try:
                    response = http_json(
                        base_url + "/v1/chat/completions", token, request, args.request_timeout
                    )
                    elapsed = round(time.monotonic() - before, 3)
                    content = response["choices"][0]["message"]["content"]
                    errors = validate_result(content)
                    cases.append({"case": index, "seconds": elapsed, "valid": not errors, "errors": errors})
                except (HTTPError, URLError, TimeoutError, KeyError, IndexError, TypeError, ValueError) as error:
                    cases.append({"case": index, "valid": False, "errors": [type(error).__name__]})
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
    return {
        "prompt_version": PROMPT_VERSION,
        "platform": platform.platform(),
        "backend": args.backend,
        "runtime_commit": args.runtime_commit,
        "model_revision": args.model_revision,
        "artifacts": artifacts,
        "image_max_tokens": args.image_max_tokens,
        "startup_seconds": startup_seconds,
        "backend_observed": evidence[0],
        "backend_evidence": evidence[1],
        "cases": cases,
        "median_seconds": round(statistics.median(timings), 3) if timings else None,
        "images_per_minute": round(60 * len(timings) / sum(timings), 2) if timings and sum(timings) else None,
        "passed": evidence[0] and len(cases) == len(images) and all(case["valid"] for case in cases),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, required=True, help="PrismML fork llama-server executable")
    parser.add_argument("--model", type=Path, required=True, help="Bonsai 27B Q1 GGUF")
    parser.add_argument("--mmproj", type=Path, required=True, help="matching Q8 vision projector")
    parser.add_argument("--server-sha256", required=True, help="expected SHA-256 of server executable")
    parser.add_argument("--model-sha256", required=True, help="expected SHA-256 of model GGUF")
    parser.add_argument("--mmproj-sha256", required=True, help="expected SHA-256 of projector GGUF")
    parser.add_argument("--runtime-commit", required=True, help="PrismML llama.cpp source commit")
    parser.add_argument("--model-revision", required=True, help="publisher model repository revision")
    parser.add_argument("--images", type=Path, required=True, help="directory of representative JPEG previews")
    parser.add_argument("--backend", choices=("cpu", "cuda"), required=True)
    parser.add_argument("--image-max-tokens", type=int, default=1024)
    parser.add_argument("--startup-timeout", type=int, default=300)
    parser.add_argument("--request-timeout", type=int, default=300)
    parser.add_argument("--output", type=Path, help="write JSON report; keep outside repository")
    args = parser.parse_args()
    if args.image_max_tokens < 1 or args.startup_timeout < 1 or args.request_timeout < 1:
        parser.error("token and timeout values must be positive")
    for name in ("server_sha256", "model_sha256", "mmproj_sha256"):
        if not re.fullmatch(r"[0-9a-fA-F]{64}", getattr(args, name)):
            parser.error(f"--{name.replace('_', '-')} must be a 64-digit SHA-256")
    try:
        result = run(args)
    except (OSError, ValueError, RuntimeError, TimeoutError) as error:
        print(f"Feasibility gate failed: {error}", file=sys.stderr)
        return 1
    report = json.dumps(result, indent=2)
    if args.output:
        args.output.write_text(report + "\n", encoding="utf-8")
    print(report)
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())

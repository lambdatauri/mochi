"""Create private, metadata-free JPEG previews from read-only RAW source folders."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys


RAW_EXTENSIONS = frozenset({".arw", ".cr2", ".cr3", ".dng", ".nef", ".raf"})
ORIENTATION_FILTERS = {
    1: [],
    2: ["hflip"],
    3: ["hflip", "vflip"],
    4: ["vflip"],
    5: ["transpose=clock", "hflip"],
    6: ["transpose=clock"],
    7: ["transpose=cclock", "hflip"],
    8: ["transpose=cclock"],
}


def select_evenly(paths: list[Path], count: int) -> list[Path]:
    if count < 1 or len(paths) < count:
        raise ValueError(f"need at least {count} source images; found {len(paths)}")
    return [paths[((2 * index + 1) * len(paths)) // (2 * count)] for index in range(count)]


def orientation_filter(value: int) -> str:
    try:
        filters = ORIENTATION_FILTERS[value]
    except KeyError as error:
        raise ValueError(f"unsupported EXIF orientation: {value}") from error
    return ",".join(filters + [
        "scale=1536:1536:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos"
    ])


def run_tool(command: list[str], image: bytes | None = None) -> bytes:
    result = subprocess.run(command, input=image, capture_output=True, check=False, timeout=120)
    if result.returncode != 0:
        raise RuntimeError(f"{command[0]} failed with exit code {result.returncode}")
    return result.stdout


def preview_bytes(path: Path) -> bytes:
    for tag in ("PreviewImage", "JpgFromRaw"):
        preview = run_tool(["exiftool", "-b", f"-{tag}", str(path)])
        if preview.startswith(b"\xff\xd8\xff"):
            return preview
    raise ValueError(f"no embedded JPEG preview: {path.name}")


def prepare(sources: list[Path], output: Path, per_source: int) -> list[dict]:
    selected = []
    repo_root = Path(__file__).resolve().parent.parent
    if output.resolve().is_relative_to(repo_root):
        raise ValueError("output must be outside the repository")
    for source in sources:
        if not source.is_dir():
            raise ValueError(f"source directory missing: {source}")
        paths = sorted(
            (path for path in source.iterdir()
             if path.is_file() and not path.is_symlink()
             and path.suffix.lower() in RAW_EXTENSIONS),
            key=lambda path: path.name.casefold(),
        )
        selected.extend(select_evenly(paths, per_source))
    if output.exists():
        raise ValueError(f"output already exists: {output}")
    output.mkdir(parents=True)
    manifest = []
    for index, source in enumerate(selected, 1):
        orientation_text = run_tool(
            ["exiftool", "-s3", "-n", "-Orientation", str(source)]
        ).decode("ascii").strip()
        orientation = int(orientation_text) if orientation_text else 1
        jpeg = preview_bytes(source)
        output_name = f"{index:03d}.jpg"
        run_tool([
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-i", "pipe:0",
            "-vf", orientation_filter(orientation), "-map_metadata", "-1",
            "-frames:v", "1", "-q:v", "3", "-n", str(output / output_name),
        ], image=jpeg)
        preview_path = output / output_name
        if not preview_path.is_file():
            raise RuntimeError(f"preview generation failed: case {index}")
        dimensions = run_tool([
            "ffprobe", "-v", "error", "-select_streams", "v:0",
            "-show_entries", "stream=width,height", "-of", "csv=p=0", str(preview_path),
        ]).decode("ascii").strip()
        width, height = (int(part) for part in dimensions.split(","))
        if min(width, height) < 1 or max(width, height) > 1536:
            raise RuntimeError(f"preview dimensions outside 1..1536: case {index}")
        manifest.append({
            "case": index,
            "source": str(source),
            "preview": output_name,
            "preview_sha256": hashlib.sha256(preview_path.read_bytes()).hexdigest(),
            "orientation": orientation,
            "width": width,
            "height": height,
        })
    (output / "private-manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    return manifest


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", action="append", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--per-source", type=int, default=25)
    args = parser.parse_args()
    try:
        manifest = prepare(args.source, args.output, args.per_source)
    except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
        print(f"Corpus preparation failed: {error}", file=sys.stderr)
        return 1
    print(f"Prepared {len(manifest)} private JPEG previews in {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

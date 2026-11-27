# Bonsai vision feasibility gate

This gate precedes the full application UI and inference pipeline; independent content identity, SQLite, indexing, and XMP core work may proceed. Run it in a native Windows shell with the publisher's [Bonsai 27B Q1 GGUF and matching Q8 projector](https://huggingface.co/prism-ml/Bonsai-27B-gguf) and a compatible [PrismML `llama.cpp` fork](https://github.com/PrismML-Eng/llama.cpp). The [publisher's demo](https://github.com/PrismML-Eng/Bonsai-demo) documents Windows CPU and CUDA builds. Keep models, binaries, photographs, and reports outside this repository. Record expected SHA-256 values, model repository revision, and runtime source commit from a trusted download record. The harness verifies SHA-256 before executing the server. It does not download or authenticate artifacts itself.

Prepare at least 50 representative 1536-pixel-or-smaller JPEG previews: indoor and outdoor scenes, people, animals, difficult light, and detail-rich images. Use photographs you have permission to test. The harness sends image bytes only to the loopback server it launches, records validation errors and timing in its public report, and saves image names and responses only when a private review file is requested. It uses the `loupe-photo-v1` prompt and schema from the implementation plan.

For RAW folders, `python3 scripts/prepare_feasibility_corpus.py --source <first-folder> --source <second-folder> --output <private-cache-folder> --per-source 25` samples each folder evenly, extracts embedded JPEGs locally with ExifTool, applies EXIF orientation, resizes with FFmpeg, strips metadata, and writes a private source mapping. It refuses an existing output folder and repository-internal output. Review the selected previews for scene diversity before treating them as representative. The gate harness requires 50 images to report `passed: true`; smaller runs are smoke tests only.

Run once per backend in PowerShell, using the native Windows Python interpreter and matching native server binary:

```powershell
$common = @{ model = 'C:\gate\Bonsai-27B-Q1_0.gguf'; mmproj = 'C:\gate\Bonsai-27B-mmproj-Q8_0.gguf'; images = 'C:\gate\photos'; 'model-sha256' = '<64-digit trusted hash>'; 'mmproj-sha256' = '<64-digit trusted hash>'; 'runtime-commit' = '<source commit>'; 'model-revision' = '<repository commit>' }
py -3 scripts/feasibility_gate.py --server C:\gate\cpu\llama-server.exe --server-sha256 '<64-digit trusted CPU hash>' --runtime-archive C:\gate\cpu.zip --runtime-archive-sha256 '<64-digit publisher CPU ZIP hash>' --model $common.model --model-sha256 $common['model-sha256'] --mmproj $common.mmproj --mmproj-sha256 $common['mmproj-sha256'] --images $common.images --runtime-commit $common['runtime-commit'] --model-revision $common['model-revision'] --backend cpu --output C:\gate\cpu-report.json --review-output C:\gate\cpu-review.json
py -3 scripts/feasibility_gate.py --server C:\gate\cuda\llama-server.exe --server-sha256 '<64-digit trusted CUDA hash>' --runtime-archive C:\gate\cuda.zip --runtime-archive-sha256 '<64-digit publisher CUDA ZIP hash>' --cuda-runtime-archive C:\gate\cuda-dlls.zip --cuda-runtime-archive-sha256 '<64-digit publisher CUDA DLL ZIP hash>' --model $common.model --model-sha256 $common['model-sha256'] --mmproj $common.mmproj --mmproj-sha256 $common['mmproj-sha256'] --images $common.images --runtime-commit $common['runtime-commit'] --model-revision $common['model-revision'] --backend cuda --output C:\gate\cuda-report.json --review-output C:\gate\cuda-review.json
```

The exit code is nonzero if fewer than 50 images were tested, any result fails planned normalization and validation after one malformed-output retry, or the detailed server log does not prove the requested backend and vision-projector execution. Tags are trimmed, lowercased, and deduplicated before validation, as the plan specifies. The harness verifies the publisher ZIPs and every extracted executable/DLL before launch. Reports include startup time, per-image latency, median and p95 latency, sustained images/hour, a 10,000-image estimate, and artifact hashes. A technical `passed: true` is not the complete product gate: quality scoring and native package smoke tests remain separate. The `*-review.json` files contain image names and full model responses for private human scoring; keep them outside the repository. Compare CPU and CUDA using the same previews and `--image-max-tokens` value. Valid JSON alone does not prove photographic accuracy. The project owner scores every image for description accuracy (0–2), tag relevance (0–2), and hallucination (yes/no); the gate requires a mean of at least 1.5 on both scales and hallucinations in at most 5% of images. Report latency starts from a ready preview; record preview-generation time separately. CPU remains available as a labeled slow backend when validity and quality pass. Record hardware, driver, runtime source commit, artifact source and SHA-256, corpus description, observed quality, and measured rate for each candidate support row in a release-gate ADR under `docs/decisions/`. Certify a row only after its native package and end-to-end smoke tests pass. If Bonsai fails, evaluate the named alternative model through a plan amendment and ADR.

For private scoring, place the HTML beside the JPEG previews: `python3 scripts/review_feasibility_gate.py page --review <private-review.json> --images <private-preview-dir> --output <private-preview-dir>/quality-review.html`. Open that local HTML file, score each case, and export `mochi-quality-scores.json`; no photo or response is sent to a network service. Validate it with `python3 scripts/review_feasibility_gate.py score --scores <exported-scores.json> --report <technical-report.json> --output <private-quality-report.json>`. Keep the HTML, scores, and quality report outside this repository.

## Candidate fast models

`scripts/qwen3vl-gate.ps1` runs the same gate for Qwen3-VL Instruct 2B and 4B (Q4_K_M with a Q8_0 projector, Apache-2.0) on upstream `llama.cpp` b12359, the v1.0.0 commit. The script pins every artifact by size and SHA-256, downloads and verifies them, and runs each model on CPU and CUDA with 512 and 1024 image tokens. It uses the CUDA 13.5 build because RTX 50-series GPUs need it. Point it at the same private previews used for Bonsai and keep `-Work` outside the repository:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\qwen3vl-gate.ps1 -Images C:\gate\photos
```

Score each review file with `review_feasibility_gate.py` as above. A candidate becomes a model profile only through a plan amendment and a release-gate ADR (§6.1).

For local harness tests:

```text
python3 -m unittest discover -s scripts/tests
```

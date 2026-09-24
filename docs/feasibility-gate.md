# Bonsai vision feasibility gate

This gate precedes Loupe's application, indexing, and UI implementation. Run it in a native Windows shell with the publisher's [Bonsai 27B Q1 GGUF and matching Q8 projector](https://huggingface.co/prism-ml/Bonsai-27B-gguf) and a compatible [PrismML `llama.cpp` fork](https://github.com/PrismML-Eng/llama.cpp). The [publisher's demo](https://github.com/PrismML-Eng/Bonsai-demo) documents Windows CPU and CUDA builds. Keep models, binaries, photographs, and reports outside this repository. Record expected SHA-256 values, model repository revision, and runtime source commit from a trusted download record. The harness verifies SHA-256 before executing the server. It does not download or authenticate artifacts itself.

Prepare at least 50 representative 1536-pixel-or-smaller JPEG previews: indoor and outdoor scenes, people, animals, difficult light, and detail-rich images. Use photographs you have permission to test. The harness sends image bytes only to the loopback server it launches, records validation errors and timing, and does not save model responses or image paths. It uses the `loupe-photo-v1` prompt and schema from the implementation plan.

Run once per backend in PowerShell, using the native Windows Python interpreter and matching native server binary:

```powershell
$common = @{ model = 'C:\gate\Bonsai-27B-Q1_0.gguf'; mmproj = 'C:\gate\Bonsai-27B-mmproj-Q8_0.gguf'; images = 'C:\gate\photos'; 'model-sha256' = '<64-digit trusted hash>'; 'mmproj-sha256' = '<64-digit trusted hash>'; 'runtime-commit' = '<source commit>'; 'model-revision' = '<repository commit>' }
py -3 scripts/feasibility_gate.py --server C:\gate\cpu\llama-server.exe --server-sha256 '<64-digit trusted CPU hash>' --model $common.model --model-sha256 $common['model-sha256'] --mmproj $common.mmproj --mmproj-sha256 $common['mmproj-sha256'] --images $common.images --runtime-commit $common['runtime-commit'] --model-revision $common['model-revision'] --backend cpu --output C:\gate\cpu-report.json
py -3 scripts/feasibility_gate.py --server C:\gate\cuda\llama-server.exe --server-sha256 '<64-digit trusted CUDA hash>' --model $common.model --model-sha256 $common['model-sha256'] --mmproj $common.mmproj --mmproj-sha256 $common['mmproj-sha256'] --images $common.images --runtime-commit $common['runtime-commit'] --model-revision $common['model-revision'] --backend cuda --output C:\gate\cuda-report.json
```

The exit code is nonzero if any result fails the planned structure or the server log does not prove the requested backend. Reports include startup time, per-image latency, median latency, images per minute, and artifact hashes. Compare CPU and CUDA using the same previews and `--image-max-tokens` value. Valid JSON alone does not prove photographic accuracy. The project owner scores every image for description accuracy (0–2), tag relevance (0–2), and hallucination (yes/no); the gate requires a mean of at least 1.5 on both scales and hallucinations in at most 5% of images. The report's per-image latency covers inference only, so add measured preview-generation time when judging end-to-end throughput against the thresholds in the ADR. A CPU run that is valid and accurate but slow keeps CPU available as a labeled slow backend; Windows support may rest on the CUDA result. Record hardware, driver, runtime source commit, artifact source and SHA-256, corpus description, observed quality, and acceptable throughput decision in a release-gate ADR under `docs/decisions/`. Do not claim Windows support until the CUDA run passes its thresholds, the CPU run produces valid output, quality passes, and packaging smoke tests pass. If Bonsai fails, evaluate the named alternative model through a plan amendment and ADR.

For local harness tests:

```text
python3 -m unittest discover -s scripts/tests
```

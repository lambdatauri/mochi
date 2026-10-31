# ADR 0029: Opt-in vision packs for scene tags, search, and animals

Status: accepted. Gate 1 passed for the scene pack on Windows x64 and Linux x64 CPU, and gate 2 fixed the aurora cutoff; the other release gates are pending (below). Amends plan §1, §2.1, §3.1, §6, §7, and §10: semantic embeddings and search by meaning enter the MVP, ONNX Runtime joins `llama.cpp` as a second local runtime, and Bonsai becomes one opt-in pack among three. Amends ADR 0025: the `aurora` plugin moves to the scene pack.

## Context

The owner found the `loupe-photo-v3` tags not useful. On 7,313 analyses Bonsai returns 11.7 tags per image against a maximum of 12, padding with synonyms (`night`, `nighttime`, `darkness`, `dark sky`; `stars`, `starry`, `starfield`) and filler (`outdoor`, `tranquil`). `night`, `silhouette`, and `darkness` are each on about 75% of images, so they narrow nothing. A better prompt would change every analysis key, and re-running Bonsai is a real cost: about 4.5 s per image on CUDA and about 34 times slower on CPU (ADR 0004), roughly 6 days of GPU time for the owner's 119,006 previews.

An experiment outside the repository (private outputs with the owner's data; scripts `scripts/embedding_experiment.py`, `scripts/animal_experiment.py`, `scripts/vision_cpu_bench.py`) tested image embeddings instead:

- **Scene tags.** SigLIP 2 embeds each preview once. A tag is a text prompt compared with the stored embedding, so adding or changing a tag never re-runs the model. Agreement with Bonsai tags (AUC, 15 labels, 7,384 analysed images) was 0.957 for ViT-B/16-256 and 0.975 for SO400M/16-384; concrete subjects (fireworks, baseball, eclipse, aurora, waterfall) scored 0.98–1.00. Sigmoid scores are not comparable across labels, so every tag needs its own cutoff.
- **Aurora.** Zero-shot against the reference labels of ADR 0025 (140 images, 27 red): aurora 0.999, green 0.991, red 0.987 AUC with ViT-B/16-256. Cutoffs held when one night was left out (worst precision 0.88, recall 0.88). This matches the Bonsai question plugin without a second model request.
- **Search by meaning.** Text queries encoded by the same model found fireworks, eclipses, cranes, and moonrises with precision 0.86–1.00 in the top 50.
- **Animals.** MegaDetector v5a boxes animals; BioCLIP 2 names each crop against the Tree of Life (867,455 species). Among the 1,992 most animal-like unanalysed images by SigLIP score, MegaDetector confirmed 1,869. The owner reviewed the Parc Omega (QC) and Parque Tricao (Chile) crops and found the names right. Failures: a closed species list forced a garter snake into "canada goose"; look-alike wild birds (rusty blackbird, fish crow for American crows); non-visible taxa such as a mite named on dog photos; boxes under 0.5 confidence.
- **CPU.** Ryzen 9 5900XT, PyTorch fp32, threads pinned: SigLIP 2 ViT-B/16-256 105 ms per preview at 8 threads and 176 ms at 4 (about 3.5–5.8 h for 119k previews); BioCLIP 2 310 ms per crop; MegaDetector 1.18 s per image. SO400M took 1.04 s per preview.

## Decision

- **Three opt-in packs** in Settings → AI, each off by default with its own consent, download, and verification (§6.3):
  - **Scene tags & search:** SigLIP 2 ViT-B/16-256 image and text encoders. Adds scene tags, aurora tags, and search by meaning.
  - **Animal identification:** MegaDetector, the BioCLIP 2 image encoder, and a trimmed species table. **Requires the scene pack**, which selects the candidate images (about 1.6% of the owner's library), so the detector never runs on every image.
  - **Descriptions:** the existing Bonsai profile (§6.1–6.6), unchanged.
- Mochi indexes, previews, and searches by text with no pack enabled.
- **Runtime.** Vision models run in ONNX Runtime inside a supervised `mochi-vision-worker` process, like the LibRaw worker: newline-delimited JSON over stdio, restarted after a crash, never linked into the Tauri process. CPU is always available; GPU execution providers are added only after their own native gate. Models and the ONNX Runtime library are pinned and verified like the `llama.cpp` runtime.
- **Storage.** One embedding per logical asset and model, half precision, in SQLite. Search by meaning compares a query embedding with every stored embedding in memory (768 values per image, about 180 MB for 119k images). No vector database.
- **Tags from stored scores.** A versioned concept set lists each tag's prompt and cutoff. Tags are derived in the §6.5 projection with the AI origin, so a cutoff or prompt change re-scores stored embeddings without running the image model. User edits and vocabulary rules apply as for every AI tag.
- **Aurora moves to the scene pack** as `aurora`, `green aurora`, and `red aurora`. The Bonsai `aurora` question plugin stays available until the scene pack ships; while both are enabled, the plugin's tags are hidden. The `moon` computed plugin is unchanged.
- **Animal naming rules.**
  - Search the full species table, minus taxa too small to photograph (mites, microbes, fungi).
  - Keep boxes with detector confidence ≥ 0.5.
  - Below a species score of about 0.5, tag the broader name ("bird", "deer", "cat").
  - Show regional common names (moose, not "Eurasian elk").
- **Places.** The user can set a place on a folder or group. A captive place (zoo, wildlife park) carries a species list that boosts its species (×5 in the experiment) without excluding others. A wild place uses a regional range filter. With no place, only the fallback rule applies.
- **Scheduling.** Each pack follows the source's analysis mode and the `analyze_assets` scopes (§7.4). Enabling a pack asks before queueing existing images, with the count and the time estimated from the measured local rate. Vision jobs pause and cancel with AI analysis and run on their own worker, whose CPU threads come from the background budget (ADR 0028).
- **Out of scope:** finding visually similar photos, face recognition, and training models on the user's labels.

## Release gates

A pack is offered on a platform only after:

1. A native smoke test and measured throughput with ONNX Runtime on that platform's CPU, starting with Windows x64. Linux numbers above are PyTorch, not the shipped runtime.
2. Quality against owner-labelled sets: the scene concept set's cutoffs, aurora cutoffs including the 55 images where SigLIP and Bonsai disagree, and an animal crop set with per-crop labels.
3. Licence review:
   - **MegaDetector v5** weights are MIT, but the model is built on Ultralytics YOLOv5 (AGPL-3.0). If running the exported model is not clearly free of AGPL obligations, replace the detector with a permissively licensed one before shipping.
   - **BioCLIP 2** weights are MIT; the species names and text embeddings come from TreeOfLife-200M, whose source data carry mixed licences.
   - **SigLIP 2** is Apache-2.0.

## Gate results

**Gate 1, scene pack, ONNX Runtime CPU.** `.github/workflows/vision-gate.yml` runs `scripts/vision_onnx_gate.py`:

- It exports SigLIP 2 ViT-B/16-256 to ONNX and compares ONNX Runtime 1.31.1 with PyTorch 2.15.0 (CPU build).
- It times decode, preprocessing, and the image encoder on 100 public sample photos (scikit-image) re-encoded as 1536 px WebP previews, in batches of 8.
- Times are milliseconds per image, including the Python WebP decode.

| Machine | Runtime | 4 threads | 8 threads | Parity with PyTorch |
|---|---|---|---|---|
| Windows Server 2025, Xeon E5-2680 v4, 8 vCPU, 16 GB (`shared-windows-113`, run 41120239509; run 41163086033 repeated it within 1 ms) | ONNX fp32 | 246 | 184 | exact: cosine 1.0, identical probabilities |
| | ONNX dynamic int8 | 256 | 174 | fails: image cosine 0.76, top label changes |
| | PyTorch fp32 | 266 | 182 | reference |
| Linux, Ryzen 9 5900XT (owner's machine, 48 images) | ONNX fp32 | 151 | 110 | exact |
| | ONNX dynamic int8 | 97 | 73 | fails, as on Windows |
| Linux (Proxmox VM), Xeon E5-2680 v4, 6 vCPU, 12 GB (`shared-linux-114`, run 41163086033) | ONNX fp32 | 221 | 265* | exact |
| | ONNX dynamic int8 | 218 | 262* | fails, as on Windows |
| | PyTorch fp32 | 225 | 244* | reference |

\* Eight threads on six virtual CPUs oversubscribe the VM, so these are slower than 4 threads and not representative.

- **Windows and Linux x64 CPU pass gate 1 for the scene pack** in fp32. The owner's 119,006 previews would take about 7–8 h at 4 threads on these 2016 server CPUs, and about 6 h at 8 on Windows. These are gate results, not support claims: packaging and end-to-end smoke tests come with the worker.
- Run 41120239509 failed on Linux only because a CUDA-built torchvision was installed next to the CPU torch; the workflow now installs both from the CPU index.
- **Dynamic int8 is rejected.** Default, MatMul-only, per-channel, and reduced-range variants all left image cosine at 0.75–0.77, and on the Broadwell Xeon int8 is no faster. Static, calibrated quantization is untested.
- **WebP decode is a large share on Windows:** Pillow took 54 ms per preview there, against 23 ms on the Linux VM with the same Xeon model and 13 ms on the Ryzen. Mochi decodes in Rust, so the worker's decode is measured separately.
- **The text encoder is about 1.13 GB in fp32** against 372 MB for the image encoder. Concept prompts can ship as precomputed vectors; only search by meaning needs the text encoder.
- The runners are shared with other projects, so their timings can include load from other jobs.

**Gate 2, aurora presence.** The prompt "a photo of the northern lights." was scored with ViT-B/16-256 on every analysed image.

- **Disagreements with Bonsai.** The 55 images where SigLIP at 0.03 and Bonsai disagreed went to the owner, who labelled 31:
  - All 27 SigLIP-only images the owner labelled are auroras, faint green glows that Bonsai missed.
  - The 4 Bonsai-only images the owner labelled have no aurora.
  - SigLIP was right and Bonsai wrong on every one of them. The owner left 23 very dark Bonsai-only frames unlabelled.
- **Faint band.** The owner then labelled 18 of the 19 analysed images scoring 0.015–0.03 that nobody had labelled.
  - From 0.021 to 0.03, all 4 are auroras.
  - From 0.015 to 0.021, auroras and non-auroras score alike (7 and 7). A single prompt cannot separate them there.
- **Combined reference.** The Codex labels of ADR 0025 plus the owner's 49 give 189 images, 162 of them auroras. One Codex label is counted as aurora: `_MG_2206` shows a green glow behind foreground wires that Codex called inconclusive.

| Cutoff | Precision | Recall | False alarms | Missed |
|---|---|---|---|---|
| 0.015 | 0.959 | 1.000 | 7 | 0 |
| **0.021** | **1.000** | **0.951** | **0** | **8** |
| 0.03 | 1.000 | 0.926 | 0 | 12 |

- **The scene pack tags `aurora` at a probability of 0.021 or more.** The 8 misses are very faint glows. Catching them needs a second prompt or a probe trained by the developers and shipped with Mochi; training on a user's labels inside the app stays out of scope.
- The `green aurora` (0.036) and `red aurora` (about 0.10–0.16) cutoffs rest on the Codex labels only (121 green, 27 red), where they separated cleanly. Owner labels from a red-aurora night would confirm them.

The rest of gate 2 (scene concept set, animal crops) and gate 3 are open.

## Consequences

- Scene tags and search for a 119k library cost hours on CPU instead of months, and tag vocabulary changes are free.
- Two runtimes and a second worker process to package, sign, and supervise.
- The trimmed downloads are estimates (scene pack about 0.2–0.75 GB, animal pack about 1 GB); they are measured when the ONNX artifacts are built.
- Open questions:
  - Whether Bonsai tags and categories stay visible when the scene pack is on, and whether categories come from the scene pack.
  - The exact concept set and the regional name table.

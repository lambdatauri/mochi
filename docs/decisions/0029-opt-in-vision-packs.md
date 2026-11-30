# ADR 0029: Opt-in vision packs for scene tags, search, and animals

Status: accepted. Gate 1 passed for the scene pack on Windows x64 and Linux x64 CPU, through Python and through the shipped Rust worker, and for the animal pack's models through Python on both; gate 2 fixed the aurora cutoff and the first scene concept set, and gate 2 for the animal pack was measured on public data (COCO val2017); gate 3 (licence review) passed on 2026-11-30 (below). On 2026-11-29 the owner chose to show both packs in Settings again. Amends plan §1, §2.1, §3.1, §6, §7, and §10: semantic embeddings and search by meaning enter the MVP, ONNX Runtime joins `llama.cpp` as a second local runtime, and Bonsai becomes one opt-in pack among three. Amends ADR 0025: the `aurora` plugin moves to the scene pack.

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
  - **Animal identification:** MegaDetector v6 `MDV6-apa-rtdetr-c` (see gate 1 below), the BioCLIP 2 image encoder, and a trimmed species table. **Requires the scene pack**, which selects the candidate images (about 1.6% of the owner's library), so the detector never runs on every image.
  - **Descriptions:** the existing Bonsai profile (§6.1–6.6), unchanged.
- Mochi indexes, previews, and searches by text with no pack enabled.
- **Runtime.** Vision models run in ONNX Runtime inside a supervised `mochi-vision-worker` process, like the LibRaw worker: newline-delimited JSON over stdio, restarted after a crash, never linked into the Tauri process. CPU is always available; GPU execution providers are added only after their own native gate. Models and the ONNX Runtime library are pinned and verified like the `llama.cpp` runtime.
- **Model source.** The scene model is downloaded directly from onnx-community's ONNX export of `google/siglip2-base-patch16-256` (`onnx/vision_model.onnx`):
  - pinned at revision `d1114256522a37ffa257a0a58017348ab0058db2`, 371,992,072 bytes, SHA-256 `f5cb1672…a7a`;
  - it reproduces the open_clip embeddings the cutoffs were measured on (cosine 0.99999–1.0 on the parity fixtures), so Mochi hosts nothing;
  - an identical copy is archived in the private `lambdatauri/mochi-artifacts` repository; if the source disappears, that copy is published with its licence and a notice and served under the same hash.
- **Runtime source.** ONNX Runtime is Microsoft's official 1.31.1 CPU build for Windows x64 and Linux x64, pinned by size and SHA-256. Its MIT licence and third-party notices ship with it.
- **Storage.** One embedding per logical asset and model, half precision, in SQLite. Search by meaning compares a query embedding with every stored embedding in memory (768 values per image, about 180 MB for 119k images). No vector database.
- **Tags from stored scores.** A versioned concept set lists each tag's prompt and cutoff. Tags are derived in the §6.5 projection with the AI origin, so a cutoff or prompt change re-scores stored embeddings without running the image model. User edits and vocabulary rules apply as for every AI tag.
- **Aurora moves to the scene pack** as `aurora`, `green aurora`, and `red aurora`. The Bonsai `aurora` question plugin stays available until the scene pack ships; while both are enabled, the plugin's tags are hidden. The `moon` computed plugin is unchanged.
- **Animal naming rules.**
  - Search the full species table, minus taxa too small to photograph (mites, microbes, fungi).
  - Keep boxes with detector confidence ≥ 0.5.
  - Below a species score of about 0.5, tag the broader name ("bird", "deer", "cat").
  - Show regional common names (moose, not "Eurasian elk").
- **Places.** The user can set a place on a folder or group. A captive place (zoo, wildlife park) carries a species list that boosts its species (×5 in the experiment) without excluding others. A wild place uses a regional range filter. With no place, only the fallback rule applies.
- **Scheduling.** The scene pack costs about 0.2 s of CPU per image, so it does not wait for a source's analysis mode: while it is installed and on, each new preview queues its embedding. **Analyze** (`analyze_assets`, §7.4) queues every installed pack and the AI model if set up, so the scene pack works without Bonsai. The animal pack is triggered by scene results. Enabling a pack asks before queueing existing images, with the count and the time estimated from the measured local rate. Vision jobs pause and cancel with AI analysis and run on their own worker, whose CPU threads come from the background budget (ADR 0028).
- **Out of scope:** finding visually similar photos, face recognition, and training models on the user's labels.

## Release gates

A pack is offered on a platform only after:

1. A native smoke test and measured throughput with ONNX Runtime on that platform's CPU, starting with Windows x64. Linux numbers above are PyTorch, not the shipped runtime.
2. Quality against labelled sets: owner-labelled for the scene concept set's cutoffs and the aurora cutoffs, including the 55 images where SigLIP and Bonsai disagree; public labelled datasets for the animal pack (amended 2026-11-29: cutoffs tuned on one owner's crops would fit that library, and the pack must work on any photo).
3. Licence review:
   - **Detector:** MegaDetector v5 weights are MIT, but the model is built on Ultralytics YOLOv5 (AGPL-3.0), so the pack uses MegaDetector v6 `MDV6-apa-rtdetr-c` instead. The MegaDetector model zoo lists it as Apache-2.0, its RT-DETRv2 source is Apache-2.0, and its Zenodo record (15398270) is CC-BY-4.0. The review confirms the weight file's licence and records the attribution CC-BY needs.
   - **BioCLIP 2** weights are MIT; the species names and text embeddings come from TreeOfLife-200M, whose source data carry mixed licences.
   - **SigLIP 2** is Apache-2.0. Google's weights are Apache-2.0 with no notice file or extra terms; onnx-community's conversion states no licence of its own, so the review records that the downloaded file is a format conversion of the Apache-2.0 model.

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

**Gate 1, the product path.** The workflow's `worker` job runs `mochi-vision-worker/tests/scene_pack.rs` with Rust 1.93.1:

- Mochi's own downloader fetches the pinned model and this target's ONNX Runtime archive from `SCENE_CATALOG`, verified by SHA-256.
- The runtime is installed as Settings does.
- The built worker embeds the four parity fixtures over its line protocol.

On the Windows runner, Rust is installed from a checksum-pinned `rustup-init` 1.28.2, because the runner has no bash for the usual toolchain action.

| Runner (run 41256438725) | Cosine vs open_clip | Worker, 512 px fixture, 4 threads |
|---|---|---|
| Windows `shared-windows-113` | 0.99998, 0.99977, 0.99964, 0.99992 | 193 ms |
| Linux `shared-linux-114` | 0.99998, 0.99977, 0.99964, 0.99992 | 185 ms |

Both runners, and the owner's Linux machine, produce identical embeddings, so the cutoffs carry over to Windows unchanged. The worker loads the model in under 2 s.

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

**Gate 2, scene concept set.** The whole library (119,006 previews) was embedded with ViT-B/16-256 in 580 s on the owner's GPU. The owner labelled 14 candidate tags in two rounds, 621 labels in all. Each tag used the prompt "a photo of {subject}.".

- **Round 1:** 24 images per tag, spread from the top of the score ranking into the tail.
- **Round 2:** 24 images per kept tag around a provisional cutoff, in shuffled order with the cutoff hidden.

How the cutoffs were set:

- Each tag's labels were sorted by score into bands of 6.
- Each band's yes-rate was weighted by the number of library images in that band.
- The cutoff is the lowest band edge that keeps estimated precision at 0.90 or more.
- Recall is counted only down to the lowest labelled score. The images below it were never sampled.
- Each band rests on 6 labels, so the estimates are rough.

| Tag | Cutoff | Precision | Recall in labelled range | Images tagged |
|---|---|---|---|---|
| baseball | 0.0017 | 0.98 | 1.00 | 439 |
| bird | 0.0003 | 0.97 | 1.00 | 5,202 |
| city skyline at night | 0.023 | 1.00 | 0.66 | 20,001 |
| fireworks | 0.012 | 0.97 | 0.58 | 485 |
| milky way | 0.061 | 0.95 | 0.49 | 2,867 |
| construction cranes | 0.0025 | 1.00 | 0.44 | 670 |
| waterfall | 0.063 | 1.00 | 0.27 | 490 |
| mammal | 0.017 | 1.00 | 0.27 | 602 |
| lake | 0.026 | 1.00 | 0.22 | 2,382 |
| moon | 0.31 | 1.00 | 0.13 | 1,905 |
| solar eclipse | 0.37 | 0.91 | 0.08 | 1,827 |

- **The first concept set ships these 11 tags plus the three aurora tags, with precision-first cutoffs.** A tag that is missing is acceptable; a tag that is often wrong is not.
- **Solar eclipse is scored against look-alikes.** Its score is its softmax share against "a crescent moon", "a full moon", "the sun", and "the moon behind clouds". This raised its round-1 AUC from 0.935 to 0.991, because crescent moons had scored as eclipses.
- **Dropped:**
  - **Star trails:** light painting, aircraft and satellite streaks, and car trails scored as high as real star trails.
  - **Meteor:** single streaks are indistinguishable from satellites.
  - **River:** its cutoff fell to about zero and would tag 30,547 images. It needs its own review before it ships.
  - Look-alike prompts made star trails and meteor worse.
- **Low recall comes from a mixed middle band.** For moon, solar eclipse, lake, waterfall, and mammal, matches and non-matches score alike across thousands of images, so no cutoff separates them. Raising recall needs another method, for example several prompts per tag or small classifiers shipped with Mochi.
- **The animal-pack trigger needs its own cutoff.** At the mammal tag's cutoff, most mammals never reach the detector. The trigger must use a low, recall-oriented score across the animal concepts and let the detector decide. It is chosen separately from the tag cutoffs.

Gate 2 is partly met: the scene pack's tags are precise, but five of them miss most matches. The animal pack's gate 2 and gate 3 are below.

**Gate 1, animal pack, ONNX Runtime CPU.** `scripts/animal_onnx_gate.py`, also run by the workflow's `animal` job, exports both models and compares ONNX Runtime 1.31.1 with PyTorch 2.15.0 (CPU) on the scikit-image sample photos:

- **Detector:** MegaDetector v6 `MDV6-apa-rtdetr-c` (RT-DETRv2-S, 20M parameters, 81.1% animal recall in the model zoo against 74.8% for the MIT YOLOv9-c). It replaces v5a because of v5's AGPL lineage. RT-DETR needs no NMS, so the exported graph returns final boxes, classes, and scores. The weights (SHA-256 `4814cdbc…`) load as tensors only, and only the vendored Apache-2.0 RT-DETRv2 source is used (microsoft/Biodiversity `d3e0a06`), with no AGPL package installed.
- **Classifier:** the BioCLIP 2 image encoder at revision `2957b32`.

| | ONNX size | Parity with PyTorch | ms on 4 threads (Ryzen 9 5900XT) |
|---|---|---|---|
| Detector | 80 MB | all 70 boxes ≥ 0.2 matched, IoU 1.0, score difference 0.0000 | 187 per 1536 px image, decode included |
| BioCLIP 2 image | 1,217 MB (fp32) | cosine 1.00000 on 39 inputs | 427 per crop |

Findings:

- v6 at 187 ms per image is about 6 times faster than v5a's 1.18 s in PyTorch, so at 1.6% of a 119k library the detector costs about 6 minutes.
- The detector found the cat ("animal" 0.92) and the astronaut ("person" 0.86). Off its camera-trap domain it was confidently wrong: a coffee cup scored "vehicle" 0.91, a colour wheel "person" 0.95, a retina image "animal" 0.66, and a micrograph 16 "animal" boxes up to 0.51. The scene pack's candidate selection keeps such images away from the detector, and gate 2 sets the box cutoff on the owner's crops.
- BioCLIP 2 dominates the size: fp32 is too large for the pack's 1 GB estimate, so the shipped encoder needs fp16 weights (about 0.6 GB), with parity checked again.
- The workflow's `animal` job (run 41319190828) matched PyTorch exactly on both shared runners (Xeon E5-2680 v4): Windows 338 ms per image and 655 ms per crop on 4 threads, 243 and 444 ms on 8; Linux 319 and 732 ms on 4 threads, slower on 8 because the runner is shared.
- Still to do for gate 1: the Rust worker path.

**Animal pack artifacts.** `scripts/build_animal_pack.py` builds the pack's four files reproducibly (identical SHA-256 on rebuild):

| File | Size | What |
|---|---|---|
| `detector.onnx` | 80 MB | MDV6-apa-rtdetr-c as gate 1 exports it |
| `bioclip2-image.onnx` | 609 MB | BioCLIP 2 image encoder; every large weight stored as fp16 and cast to fp32 when ONNX Runtime loads it, so the file halves and the arithmetic stays fp32 (cosine 1.00000 against PyTorch fp32) |
| `species-v1.f16` | 122 MB | 79,485 text embeddings, 768 dims, little-endian fp16 |
| `species-v1.json` | 8 MB | their lineage and common names, and BioCLIP 2's logit scale (100) |

The download is about 0.82 GB, inside the 1 GB estimate.

- **Species table.** From TreeOfLife-200M's precomputed BioCLIP 2 text embeddings (`5f2dc49`, 867,455 species). Kept: animals only; every vertebrate class; other animals only with a common name, which marks the species people notice and drops most fossils; minus groups too small to photograph (mites and ticks, springtails, copepods, ostracods, rotifers, nematodes, bryozoans, and others). Result: 79,485 species (22,363 insects, 11,131 birds, 8,475 squamates, 5,958 mammals, 5,777 amphibians).
- **Preprocessing.** Crops are squashed to 224×224 and normalised as pybioclip does, with no centre crop. open_clip's default centre crop cut the edges off non-square crops and changed the top species on 21% of the owner's crops.
- **Owner crops.** On the experiment's 2,079 crops, the fp16 encoder and trimmed table agree with the full fp32 table's top species on 97.0%, and on 99.9% of the 2,019 whose top species is kept; the rest are mostly mites and fungi the trim removes on purpose. 1,348 crops are named to species, 33 get no tag, and the broader tags are led by mammal, bird, carnivore, songbird, rodent, and dog.
- **Tags.** Mochi names the species at probability 0.5 or more, then adds the plain name of each broader group (genus to class) whose summed probability is at least 0.5, from a curated list of 211 groups (`mochi-core/src/animals/broad-names-v1.json`): a Canada goose gets "canada goose", "duck, goose, or swan", "waterfowl", and "bird"; an uncertain deer gets only "deer" and the names above it. `mochi-core::animals` implements the rule and is tested against the Python reference on a fixture cut from the real table.
- **Licences (gate 3).** TreeOfLife-200M is CC0 as a compilation; its images carry other licences, but the pack uses only taxonomy, common names, and text embeddings computed by BioCLIP 2 (MIT). Gate 3 found that the common names come from the GBIF Backbone Taxonomy (CC-BY-4.0) and need attribution. Regional names (for example "moose" for *Alces alces*, listed as "Eurasian Elk") are fixed by the species curation (gate 2 below).
- **Hosting.** No upstream publishes these files in a form ONNX Runtime can run (the detector and BioCLIP 2 exist only as PyTorch weights; the full species table is 2.6 GB), so Mochi publishes its builds as the immutable release `animal-pack-v1` of the public repository `lambdatauri/mochi-models`, with the licence texts, a NOTICE, and the attributions the licences require. `mochi-inference::ANIMAL_CATALOG` pins each file by URL, size, and SHA-256, and an ignored test downloads and verifies all four with Mochi's downloader. A copy, with the detector's source weights, is archived in the private `lambdatauri/mochi-artifacts`.

**Animal pack trigger.** The scene pack's bird and mammal prompts make a poor trigger: on the owner's library, sending the 5% of images with the highest bird or mammal score to the detector catches only 64% of the 1,934 images the detector confirmed as animals in the experiment. The trigger uses 23 animal prompts instead ("a photo of an animal.", "a dog", "a deer", "a snake", "an insect", "a wild animal", "a pet", and others; `mochi-core::scene::ANIMAL_TRIGGER_PROMPTS`): an image is a candidate when any prompt's probability reaches 0.005. That selects 5% of the library (about 6,000 images) and 98% of the confirmed animal images. The confirmed set came from an earlier SigLIP ranking, so its recall is optimistic; gate 2 below measured 46% on public photos and replaced it.

**Gate 2, animal pack, public data (2026-11-29).** The pinned pack files ran through the Python reference (parity with the worker is the `worker` job's check) on COCO val2017: 5,000 images, 945 of them with an animal covering at least 1% of the frame among COCO's ten animal classes. Every box down to 0.2 was cached with BioCLIP's top species and group sums, so each cutoff was swept without re-running the models. COCO labels no other animals, so boxes on unlabelled animals count against precision until inspected; a sample of them was inspected by eye. Scripts and numbers are kept outside the repository with the other experiments.

- **Trigger version 1 was the bottleneck.** It sent 51% of the animal images to the detector, and 46% got a box, against 84% when the detector reads every image. Sheep (11%), elephants (25%), dogs (35%), and horses (36%) were missed most. Running the detector on every image is not an answer: it flags 387 of the 3,984 animal-free images, against 5 behind the trigger.
- **Trigger version 2** (`ANIMAL_TRIGGER_VERSION` 2) adds 30 prompts (sheep, goat, elephant, giraffe, zebra, farm animals, livestock, and animals COCO cannot check, such as owl, goose, fox, seal) and lowers the cutoff to 0.0005 for the dog, cat, horse, pet, and animal prompts. Rewording those prompts ("a person with a dog", "a cat indoors", "a horse and rider") did not help. It finds 76.5% of the animal images, sends 0.35% of animal-free images to the detector, and keeps 5 false flags; on the owner's library it selects 6.0% of images instead of 5.0% and keeps every image the detector had confirmed. Migration 0021 clears the stored candidate flags.
- **Detector.** At 0.5 its only false flags on animal-free images were 4 plush toys; the fifth was real butterflies. Matched against COCO's boxes it is 76% precise, but most unmatched boxes in an inspected sample were real animals (loose or duplicate boxes, parts, unlabelled animals), with 3 or 4 errors in 24 (a person, dark corners). The 0.5 cutoff stays.
- **Names.** On 654 matched boxes, broader tags were right 97.7% of the time at 0.5 (97–99% from 0.3 to 0.8), so `BROAD_MIN` stays. Species names went to 51% of boxes and were right 85.5% of the time; raising `SPECIES_MIN` did not help (86% at best), because the errors were confident: cattle named yak (8) or banteng (7), sheep named *Ovis gmelini* (4). Fossils also reached the top (*Megalonyx*, *Ursus vitabilis*).
- **Species curation** (`species-curation-v1.json`, built by `scripts/build_species_curation.py`; `ANIMAL_PREPROCESS_VERSION` 2) removes 2,066 of the 79,485 rows: 884 synonym rows, 1,099 unnamed rows the Paleobiology Database lists as extinct, 4 trilobites, and 79 extinct species reviewed by hand (named rows PBDB flags, and two fossil bears PBDB lacks). PBDB's extinct flag also marks living species with a fossil record (moose, martial eagle, chameleons), so named rows are never removed by it alone. It merges banteng and kouprey into cattle, *Ovis gmelini* into sheep, *Equus ferus* into horse, and *Cavia cobaya* into guinea pig, and renames eleven species: "Muflon" becomes sheep, "Domestic Dog" (the row covers wolves too) becomes "dog or gray wolf", *Canis lycaon* "eastern wolf", "Eurasian Elk" "moose", "Great Northern Diver" "common loon", "Red Junglefowl" "chicken", "Ass" "donkey". The published files are unchanged. Re-run on COCO with the curation, species names went to 60% of matched boxes (from 51%) and were right 92.0% of the time (from 85.5%); the eight yak errors remain, and broader tags stayed at 97.7%. Three dog boxes lost a "mammal" tag they had owed to fossil *Homo* rows. COCO checks birds only as birds; species accuracy for birds was not measured, because the fine-grained bird sets (NABirds) are only available through a manual sign-up.

**Gate 3, licence review (2026-11-30).** Every file the packs download was checked against its publisher's own pages (model cards, Zenodo, GitHub licence files, dataset cards, the GBIF API). Findings:

| File | Licence found | Obligations | Status |
|---|---|---|---|
| `detector.onnx` (MegaDetector v6 `MDV6-apa-rtdetr-c`) | Apache-2.0 for this variant (MegaDetector model zoo); CC-BY-4.0 for the whole Zenodo record (15398270) that holds the `.pth`; RT-DETRv2 code Apache-2.0 (lyuwenyu/RT-DETR); microsoft/Biodiversity code MIT | Both licences allow redistribution of a converted model with attribution, so the pack meets both: Apache-2.0 and CC-BY-4.0 texts, the Zenodo DOI and authors, and RT-DETRv2's authors in `mochi-models`' README and NOTICE | Met |
| `bioclip2-image.onnx` (BioCLIP 2) | MIT (model card and citation metadata) | Copyright notice and licence text, published with the release | Met |
| `species-v1.*` (TreeOfLife-200M names and BioCLIP 2 text embeddings) | Compilation CC0; the images carry other licences but are not used. The common names come from the GBIF Backbone Taxonomy's `VernacularName.tsv`, which is CC-BY-4.0 (GBIF Secretariat, doi:10.15468/39omei) | Attribution to GBIF. The earlier notices called the table CC0 only; corrected in Mochi's `THIRD-PARTY-NOTICES.md` and in `mochi-models` | Met after the correction |
| `vision_model.onnx` (SigLIP 2, onnx-community conversion) | Apache-2.0 on Google's model card; Google's big_vision SigLIP 2 page licenses software under Apache-2.0 and "all other materials" under CC-BY-4.0; the conversion states no licence | Attribution to Google LLC, which satisfies either reading; the file is a format conversion of the Apache-2.0 model | Met |
| ONNX Runtime 1.31.1 archives | MIT, with Microsoft's `ThirdPartyNotices.txt` inside each archive | Mirrored unmodified with the licence in `mochi-models` | Met |
| `species-curation-v1.json` (built into Mochi) | Derived from Paleobiology Database lists, CC-BY-4.0 | Credited in `THIRD-PARTY-NOTICES.md` | Met |
| COCO val2017 | Used only to measure gate 2; nothing from it is shipped or published, only aggregate numbers | None for Mochi | Not applicable |

Upstream training data (LAION-2B for BioCLIP 2's base, WebLI for SigLIP 2) carries no terms on the published weights. This review records the licences as their publishers state them; it is not legal advice.

The review also found a naming issue: TreeOfLife-200M keeps the first English common name for each species and otherwise the first in any language, so some invertebrates get Swedish or Danish names ("gyllenpanspindel"). It affects species photographers rarely meet; a later curation version can fall back to the binomial instead.

## Implementation notes

First code for the scene pack (`mochi-vision-worker`, migration 0017, `mochi-core::scene`):

- **Runtime hosting.** Microsoft's release URLs for ONNX Runtime 1.31.1 stopped resolving on 2026-11-29 (the `microsoft/onnxruntime` repository returns 404), which broke scene pack setup on every platform. The unmodified Linux and Windows x64 archives are mirrored in the immutable release `onnxruntime-1.31.1` of `lambdatauri/mochi-models`, with the same sizes and SHA-256, so verification is unchanged.
- **Worker.** `ort` 2.0.0-rc.14 with `load-dynamic`: no ONNX Runtime binary is fetched or linked at build time, and the worker loads the verified library at start. Previews are decoded and resized in pure Rust (`image`, `fast_image_resize` Catmull-Rom), with no `unsafe` code in Mochi. The worker matches open_clip with PyTorch at cosine 0.9996 or better on public test photographs.
- **Speed.** An optimized worker embeds a 1536-pixel preview in about 0.13 s on 4 threads. An unoptimized debug build is about 6 times slower, because of the image resize; development launches use a release worker.
- **Storage.** Embeddings are stored as half-precision floats keyed by the model identity above. Prompt vectors for the 18 prompts are exported once from the text encoder (`scripts/export_scene_concepts.py`) and embedded in Mochi, so tags need no text model at run time. Rust scores match the Python reference to within 0.1%.
- **Projection bug.** No handler was registered for `search_projection` jobs, so rebuilds queued by vocabulary rules and plugin switches never ran: the owner's library had 632 stale assets. The fix registers one, and startup resumes interrupted rebuilds.
- **Animal pack.** The same `mochi-vision-worker` binary runs in an animals mode, as a second supervised process on the scene pack's ONNX Runtime. It detects with MDV6-apa-rtdetr-c, crops each animal box of confidence 0.5 or more, embeds the crop with BioCLIP 2, and names it with `mochi-core::animals`; it returns boxes as fractions of the preview, the top three species, and the tags. On the worker's public test photos it reproduces the Python reference's boxes, species, and tags (CI's `worker` job runs the published files on both runners); an image without animals takes about 0.18 s and the cat 0.69 s on 4 threads. Results are stored per image in `asset_animals` (migration 0018) under the pack's identity; storing a scene embedding records whether the image is a candidate and, while the animal pack is on, queues it, and **Analyze** queues candidates among the chosen images. Animal tags join the AI layer like scene tags and follow their own switch. The worker holds about 1 GB of models while it runs.

## Consequences

- Scene tags and search for a 119k library cost hours on CPU instead of months, and tag vocabulary changes are free.
- Two runtimes and a second worker process to package, sign, and supervise.
- Download sizes, as built: the scene pack 372 MB of model plus the ONNX Runtime library, the animal pack about 0.82 GB.
- Open questions:
  - Whether categories come from the scene pack. Decided 2026-11-30 for tags: while the scene pack is on, an image it has embedded takes its AI tags from the vision packs and plugins only; the description model keeps its description and categories, and its hidden tags still trigger plugins. Images not yet embedded keep the model's tags.
  - ~~The regional name table.~~ Done by the species curation (gate 2).
  - How to raise recall for the low-recall tags. Classifiers trained on these labels come from the owner's photos, and whether they generalise to other libraries is untested.

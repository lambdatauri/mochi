# Plan review: open questions

Answer inline under each **Answer:** line. "Rec" is the reviewer's recommended default; write "rec" to accept it. Line references point to `docs/implementation-plan.md`.

Items that are plain fixes with no product choice (backup before replace in §4.2, harness `--no-mmproj-offload`, thinking-mode disable) are not asked here and will be applied directly.

## A. Identity and analysis reuse

**A1. Analysis key.** Should the preview hash be part of the analysis key (L456), or only recorded as provenance?
- a) Key = content hash + model + prompt version; preview hash is provenance only. Regenerating or evicting previews never invalidates analysis.
- b) Keep preview hash in the key; regenerated previews that differ trigger re-analysis.
- Rec: a.

**Answer:** a. Previews are disposable and keyed by the RAW content hash; the index lives in a local database.

**A2. DNG and in-place metadata edits.** Lightroom writing keywords into a DNG changes its full-file hash, creating a new logical asset and re-running inference. How should Mochi reuse work?
- a) Reuse analysis when the same location path's new content yields an identical preview hash (cheap, catches most metadata-only edits).
- b) Add a secondary "image-data hash" that excludes the embedded XMP packet, used only for analysis reuse (more robust, more parsing work).
- c) Accept re-analysis on every DNG edit.
- Rec: a for MVP, b later if needed.

**Answer:** a for MVP; b later if needed (rec).

**A3. Orphaned assets.** When a location is relinked to new content and the old logical asset has no remaining locations, what happens to it?
- a) Keep as offline forever (like disconnected drives).
- b) Mark orphaned; garbage-collect preview/analysis after N days (state N).
- c) Delete immediately.
- Rec: b, 30 days.

**Answer:** b, 30 days (rec).

**A4. Definition of "Processed" (L280 vs L460).** Does an analysis from a previously active model count as processed?
- a) Yes: any completed analysis counts; dashboard separately shows "analyzed with older model".
- b) No: only analyses from the active model count.
- Rec: a.

**Answer:** a (rec).

## B. Lightroom / XMP write-back

**B1. Tags removed externally.** If Mochi wrote a tag and it later disappears from the sidecar (user removal, or Lightroom auto-write overwriting from catalog), what should Mochi do?
- a) Treat it as the user's decision: record it as externally removed and never re-add it.
- b) Re-add on next sync (risks a write loop with Lightroom auto-write).
- c) Re-add only after an explicit user "re-sync" action.
- Rec: a.

**Answer:** a (rec).

**B2. Flat vs hierarchical keywords.** Where should Mochi tags go?
- a) Hierarchical only (`Mochi|AI|<tag>`), plus the minimum flat entries Lightroom requires to display them.
- b) Both flat `dc:subject` and hierarchical (current plan, L310–311); may clutter the Lightroom keyword list.
- c) User setting per source, default a.
- Rec: c.

**Answer:** c, default a (rec).

**B3. Sidecar naming.** Which sidecar conventions should Mochi read and write?
- a) Read `IMG.xmp` and `IMG.EXT.xmp`; write only `IMG.xmp` (Lightroom convention).
- b) Lightroom convention only for both read and write.
- Rec: a.

**Answer:** a (rec).

**B4. RAW+JPEG pairs sharing a basename.** Which file owns `IMG_0001.xmp`?
- a) The RAW; JPEGs are ignored for sidecar purposes.
- b) Not applicable if JPEGs are out of scope (see C1).
- Rec: a.

**Answer:** a (rec).

## C. Scope

**C1. File types.** What does Mochi index?
- a) Proprietary RAW and DNG only.
- b) Also JPEG, HEIC, TIFF (index and analyze, never write).
- c) RAW/DNG in MVP, others post-MVP.
- Rec: c.

**Answer:** c (rec).

**C2. Network sources (SMB/NAS).** Supported in the MVP?
- a) Supported, with path + size + mtime as the hash-reuse fingerprint (no reliable file ID) and no watchers (scan-only).
- b) Allowed but labeled "experimental".
- c) Blocked in MVP.
- Rec: b.

**Answer:** b (rec).

**C3. Photos inside a cloud-sync folder (OneDrive, Dropbox, iCloud).** This is not about Mochi backing anything up. If a user adds a source folder that a sync client manages, some RAWs may be online-only placeholders. Reading one to hash it makes the sync client download the whole file.
- a) Skip placeholders by default, show count, allow an explicit per-source "download and index" opt-in.
- b) Always skip.
- c) Hash anyway.
- Rec: a.

**Answer:** a (rec).

**C4. Cameras LibRaw does not support yet.** Should Mochi still index them from their embedded preview?
- a) Yes: preview-only fallback outside LibRaw, marked "limited support".
- b) No: reject until LibRaw supports the camera.
- Rec: a if embedded-preview extraction is cheap to add; otherwise b for MVP.

**Answer:** a if embedded-preview extraction is cheap to add; otherwise b for MVP (rec). Decide during the preview-worker milestone.

**C5. Qwen alternative profile (L391).** Mochi generating and hosting its own quantized GGUFs is significant work.
- a) Drop from MVP; ship Bonsai + Custom GGUF + External server.
- b) Use a pinned third-party/publisher GGUF instead of generating one.
- c) Keep as planned.
- Rec: a or b. Also confirm the exact model name/version intended by "Qwen 3.8".

**Answer:** a (rec): drop the Qwen profile from MVP. The model-name question is moot until it returns.

## D. Feasibility gate

**D1. Target library size and hardware.** What is the reference user?
- Library size (images):
- Reference GPU (model / VRAM):
- Reference CPU and RAM:

**Answer:** Generate a versioned list of supported OS/backend/hardware configurations from native release tests. Have the app detect CPU, GPU, driver, memory, and runtime capabilities on each machine, then probe the selected backend. Do not require one fixed reference machine.

**D2. Throughput pass thresholds.** Minimum acceptable end-to-end (preview + inference) rate:
- CUDA on reference GPU: ____ images/hour
- CPU on reference CPU: ____ images/hour
- Rec: pick so the reference library finishes in ≤ 1 week of normal app uptime on GPU. Example: 50k images over 7 days × 8 h/day needs ≈ 900 images/hour.

**Answer:** Measure and publish throughput for each supported configuration. The app measures its own processing rate and estimates the pending library's completion time; there is no single global images/hour threshold.

**D3. What if CPU passes validity but fails throughput?** "CPU fallback must remain available."
- a) CPU stays available but is labeled "slow"; Windows support can still be claimed on CUDA alone.
- b) CPU must meet its threshold or Windows support is not claimed.
- c) Ship a smaller CPU-specific model profile (needs a separate gate).
- Rec: a.

**Answer:** a (rec).

**D4. Bonsai fails the gate.** Pre-agreed next step?
- a) Evaluate another model as default (name it) through a plan amendment + ADR.
- b) Evaluate upstream `llama.cpp` with a different quantization of Bonsai.
- c) Pause the project.
- Rec: a, with the candidate named now.

**Answer:** a. Candidate model still to be named before the Windows gate runs.

**D5. Quality evaluation.** How is description/tag quality judged?
- Corpus size (rec ≥ 50 images across the listed scene types):
- Rubric (rec: per image, score description accuracy 0–2, tag relevance 0–2, hallucination yes/no; pass = mean ≥ 1.5 and hallucination ≤ 5%):
- Who scores:

**Answer:** Rec: at least 50 images across the listed scene types; rubric as stated; scored by the project owner.

**D6. Blocking scope.** AGENTS.md blocks all UI and pipeline work until the gate passes.
- a) Keep the full block.
- b) Block only inference-dependent work; allow hashing, SQLite, and XMP crates to proceed in parallel.
- Rec: b.

**Answer:** b (rec).

## E. Performance and UX

**E1. Before hashing completes.** First full hash of a large library can take hours.
- a) Show discovered files immediately as provisional (thumbnails where cheap), dedupe after hashing.
- b) Show only hashed assets, with byte progress (current plan).
- Rec: a, if the provisional state stays out of the domain model's identity rules.

**Answer:** a (rec).

**E2. Pipeline ordering (L480).** Must the whole library be hashed before any preview or inference?
- a) No: per-asset ordering (hash → preview → inference); duplicates found later just attach.
- b) Yes: global hashing phase first.
- Rec: a.

**Answer:** a (rec).

**E3. Grid thumbnails.** Add a small thumbnail tier separate from the 1536 px preview?
- a) Yes, ~320 px long edge, generated with the preview.
- b) No, downscale in the webview.
- Rec: a.

**Answer:** a (rec).

**E4. Preview storage location.** Previews are disposable files named by RAW content hash. Where do they live?
- a) Real OS temp directory (`%TEMP%`, `/tmp`). The OS or Windows Storage Sense may delete them at any time, and `/tmp` is often cleared on reboot.
- b) App cache directory (`%LOCALAPPDATA%\Mochi\Cache`, `~/Library/Caches/Mochi`, `$XDG_CACHE_HOME/mochi`). Still disposable and safe to delete, but the OS does not purge it on its own. This is what the plan currently says (L140).
- Rec: b. Under a, images on a disconnected drive lose their thumbnails whenever temp is cleaned, and they can't be regenerated until the drive returns.

**Answer:** b by default. Users can choose another preview folder in Settings, using the relocation flow the plan already specifies (copy, verify, atomic switch, optional removal of the old folder; L375). Mochi refuses a folder inside or overlapping a library source, and warns if the chosen folder is an OS temp directory or on removable media.

**E4b. Preview cache size.** 100k previews at 1536 px are roughly 30–60 GB against the planned 20 GB default.
- New default limit:
- When previews for offline images alone exceed the limit: (a) exceed the limit and warn, (b) evict them too (thumbnails come back when the drive reconnects).
- Rec: default 50 GB or 10% of free space, whichever is smaller; option b fits "previews are disposable".

**Answer:** Default 50 GB or 10% of free space, whichever is smaller; option b (rec).

**E5. GPU→CPU fallback notice (L413).**
- a) Fall back and show a persistent banner with the reason.
- b) Pause processing and ask the user.
- Rec: a.

**Answer:** a (rec).

**E6. Battery and sleep.**
- a) Pause inference on battery by default; prevent sleep while processing only if the user opts in.
- b) No special handling in MVP.
- Rec: a.

**Answer:** a (rec).

## F. Operations and distribution

**F1. Runtime binaries.** Who builds, signs, and hosts the `llama-server` builds (fork CPU/CUDA)?
- a) Mochi CI builds from the pinned commit, signs with the Mochi certificate, hosts on GitHub Releases.
- b) Use the fork publisher's binaries as-is, verified by SHA-256.
- Rec: a (b fails SmartScreen and the signing requirement).

**Answer:** a (rec).

**F2. Manifest signing key.** Where does the manifest signing key live and how is it rotated?
- a) Offline minisign/ed25519 key; public key compiled into the app; rotation by shipping a new app version carrying both keys.
- b) Other (describe).
- Rec: a.

**Answer:** a (rec).

**F3. CUDA runtime redistribution.** Bundle cuBLAS/cudart in the runtime artifact (large download) or require a system CUDA install?
- Rec: bundle, after confirming the NVIDIA redistribution licence terms.

**Answer:** Bundle, after confirming NVIDIA redistribution licence terms (rec).

**F4. Single instance.** Enforce a single running Mochi instance per user? Rec: yes.

**Answer:** Yes (rec).

**F5. Local database safety copy.** This is local only, with no cloud involved. The SQLite index is the only record of days of AI analysis, so a corrupted file means re-running inference on the whole library.
- a) Keep N automatic snapshot copies of the database file next to it (`VACUUM INTO`, local disk only).
- b) No copies; if the DB is lost, rebuild by rescanning and re-running inference.
- Rec: a, keep 2.

**Answer:** a, keep 2 (rec).

**F6. Removing a source (`remove_source`).**
- a) Remove locations; keep assets/analyses that other locations still reference; purge the rest, including previews, after confirmation.
- b) Keep everything as offline.
- Rec: a.

**Answer:** a (rec).

**F7. Crash reporting and telemetry.** Rec: none in MVP; logs stay local and the user can export a sanitized diagnostic bundle manually.

**Answer:** None in MVP (rec).

**F8. Workspace size.** Trim the upfront trait/crate list (`ApplicationUpdater`, `CredentialStore` for loopback-only endpoints, etc.) and add them when needed? Rec: yes.

**Answer:** Yes (rec).

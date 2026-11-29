# Replacing Bonsai with a small vision model — design proposal

Date: 2026-11-28. Status: **accepted by the owner on 2026-11-28.** The owner accepted the Linux measurements below as sufficient and waived the native Windows gate run. Recorded in ADR 0037.

## Goal

Classify photos and write a short searchable description (prompt `loupe-photo-v3`: description, 5–12 tags, 1–3 categories) at much lower cost than Bonsai 27B, keeping today's user flow: the user turns the feature on in Settings, Mochi downloads pinned, SHA-256-verified artifacts, and analysis runs locally with CPU fallback.

## Recommendation

**Qwen3-VL 2B Instruct (Q4_K_M + Q8_0 projector) on upstream `llama.cpp` b12359 replaces Bonsai as the Descriptions pack's default.** Qwen3-VL 4B Instruct is offered as an optional "Higher quality" choice for computers with a GPU. Bonsai stays selectable until the owner retires it.

Why:

- Fastest model that produced 50/50 valid structured results on both CPU and CUDA.
- About 15× faster than Bonsai on CPU and 7× faster on CUDA on the same machine, with a third of the download.
- Apache-2.0. Official Qwen GGUF repository. No licence threshold.
- Same engine shape as today: a supervised `llama-server` sidecar, the same OpenAI-compatible request, structured output, logprobs for question plugins. Only the pinned files change, and the Prism fork is no longer needed.

## Measurements

Linux run, accepted by the owner as the adoption evidence. Ryzen 9 5900XT (16 cores), RTX 5060 Ti 16 GB, `llama.cpp` b12359 (commit `b1b770d`) except Bonsai, which uses the pinned Prism fork `842b188`. Same 50-image corpus, prompt `loupe-photo-v3`, temperature 0.1, preview → validated result. Image-token cap 512 unless noted.

| Model | Download | CPU median s | CPU img/h | CUDA median s | CUDA img/h | Valid (CPU/CUDA) | Licence |
|---|---|---|---|---|---|---|---|
| Bonsai 27B Q1 (1024 tok) | 4.43 GB | 138.7 (6 images) | ≈ 26 | 4.18 | ≈ 860 | 6/6 · 50/50 | Apache-2.0 |
| **Qwen3-VL 2B** | **1.55 GB** | **9.1** | **394** | **0.61** | **5,792** | **50/50 · 50/50** | Apache-2.0 |
| Qwen3-VL 4B | 2.95 GB | 14.4 | 248 | 0.92 | 3,867 | 50/50 · 50/50 | Apache-2.0 |
| Qwen3.5 2B | 1.95 GB | 11.7 | 306 | 1.16 | 3,074 | 50/50 · 50/50 | Apache-2.0 |
| Gemma 4 E2B | 4.09 GB | 12.9 | 279 | 0.85 | 4,104 | 50/50 · 50/50 | Apache-2.0 |
| LFM2.5-VL 1.6B | 1.31 GB | 32.6 | 111 | 0.73 | 4,928 | 50/50 · 50/50 | LFM Open 1.0 (≥ $10M revenue needs licence) |
| Qwen3.5 0.8B | 0.74 GB | 5.0 | 698 | 0.83 | 3,773 | 49/50 · 47/50 | Apache-2.0 |
| LFM2.5-VL 450M | 0.33 GB | 7.1 | 504 | 0.30 | 11,566 | 50/50 · 49/50 | LFM Open 1.0 |

Qwen3-VL 2B at a 1024-token cap: 17.2 s CPU, 0.79 s CUDA. 512 is enough for 1–2 sentence descriptions.

Throughput uses all 16 cores. Inside Mochi the background budget (ADR 0028) gives inference fewer threads, so in-app CPU rates will be lower for every model alike.

## Quality (informal, not the gate)

Side-by-side reading of 8 cases by the assistant. The owner's 0–2 scoring with the existing scorecard pages (`review_feasibility_gate.py`) is still required.

- **Qwen3-VL 2B:** accurate, names aurora, meteor, eclipse, Milky Way. Descriptions sometimes run to three sentences. Overuses `art-abstract` on night skies.
- **Qwen3-VL 4B / Qwen3.5 2B:** most precise and concise, best categories. Qwen3.5 2B runs about 30% slower on CPU and half as fast on CUDA as Qwen3-VL 2B.
- **Gemma 4 E2B:** vaguer ("circular orb of orange light" for an eclipse). Adds `art-abstract` almost everywhere. Largest download.
- **LFM2.5-VL (both):** wrong categories (`sports` for aurora and the Sun). 1.6B is very slow on CPU. Rejected.
- **Qwen3.5 0.8B:** hallucinates ("green nebula" for an aurora) and breaks the tag-count rule. Rejected.

The `art-abstract` habit is a prompt issue shared by several models. If the owner's scores flag it, tighten the category line in a `loupe-photo-v4` prompt rather than switching model.

## Engine alternatives considered

- **Keep `llama.cpp`, swap model (recommended).** Smallest change. Reuses the sidecar, supervisor, CPU fallback, Settings download flow, structured output, and logprob question plugins.
- **ONNX Runtime only (Florence-2 captions + SigLIP 2 scene-pack tags/categories) in `mochi-vision-worker`.** One runtime for all AI and probably 1–3 s on CPU. Rejected for now: no structured output; needs a hand-written encoder–decoder generation loop in Rust; Florence captions are generic; categories would need a new owner-labelled cutoff set; logprob question plugins would be lost. The scene pack remains the cheap complement for tags and semantic search (ADR 0029).
- **Tiny models (≤ 0.8B).** Fast but fail on validity or hallucination.

## What changes in Mochi

Owner flow stays the same: **Settings → AI → Descriptions → choose model → Download**, with size, consent, verification, smoke test and CPU fallback as today.

1. `mochi-inference/src/artifacts.rs`: add a pinned catalog for Qwen3-VL 2B (and 4B), and upstream `llama.cpp` b12359 runtimes for Windows x64 CPU/CUDA (+ cudart) and Linux x64 CPU/CUDA. Model identity `Qwen/Qwen3-VL-2B-Instruct-GGUF@52d6c8ff…:Q4_K_M+mmproj-Q8_0`.
2. `mochi-app` profiles (`ai_commands.rs`, `ai_downloads.rs`): profile per model, the new one is default for new setups; existing Bonsai users are not switched silently (plan §6.3).
3. Server launch: pass `--image-max-tokens 512` for this profile.
4. Linux CUDA: upstream ships cuBLAS and cudart in its own pinned archive, so the ADR 0018 system-toolkit requirement no longer applies for this runtime.
5. Analyses are keyed by model identity, so Bonsai results stay valid. Re-analysis with the new model is an explicit user action; user edits survive (plan §6.5).
6. Question plugins: re-derive the aurora cutoffs for the new model, or rely on the scene pack's aurora concepts (ADR 0029).

## Adoption steps

1. ADR 0037 (default model change) and the plan §6.1 / §6.7 amendment, in the same change as the code.
2. Pinned catalog and profile, with tests for artifact pins, profile selection, and fallback.
3. Owner scoring with the scorecard pages remains available but is not blocking.

Raw reports (private image names and responses) are kept outside the repository in `~/.local/share/mochi-experiments/vlm-alternatives/reports/` and `~/.local/share/mochi-experiments/qwen3vl-gate/reports/`.

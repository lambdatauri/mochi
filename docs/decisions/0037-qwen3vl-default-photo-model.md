# ADR 0037: Qwen3-VL 2B replaces Bonsai as the default photo model

Status: accepted (owner decision, 2026-11-28). The owner accepted the Linux measurements below as the adoption evidence and waived the native Windows gate run and formal scoring before adoption. Amends plan §6.1, §6.2, and §6.7.

## Context

Bonsai 27B (ADR 0004) writes good descriptions, but it is slow: on the reference Linux machine it takes 139 s per image on CPU and 4.2 s on CUDA, and it downloads 4.4 GB. Most libraries could not be analyzed on CPU in a useful time. The owner asked for a cheaper model that still classifies photos and writes a short searchable description, with the same Settings flow: choose, approve the download, verify, run locally.

## Evidence

On 2026-11-28 eight models ran on the same 50-image corpus, prompt `loupe-photo-v3`, temperature 0.1, from preview to validated result, on a Ryzen 9 5900XT and an RTX 5060 Ti 16 GB. The candidates used upstream `llama.cpp` b12359 at a 512-token image cap. Bonsai used its pinned Prism fork at 1024 tokens. Full table and quality notes: `docs/superpowers/specs/2026-11-28-fast-vision-model-design.md`.

| Model | Download | CPU s/image | CUDA s/image | Valid |
|---|---|---|---|---|
| Bonsai 27B Q1 | 4.43 GB | 138.7 (6 images) | 4.18 | all |
| **Qwen3-VL 2B Q4_K_M** | **1.55 GB** | **9.1** | **0.61** | **50/50 both** |
| Qwen3-VL 4B Q4_K_M | 2.95 GB | 14.4 | 0.92 | 50/50 both |
| Qwen3.5 2B, Gemma 4 E2B, LFM2.5-VL 1.6B | 1.3–4.1 GB | 11.7–32.6 | 0.73–1.16 | 50/50 both |
| Qwen3.5 0.8B, LFM2.5-VL 450M | 0.3–0.7 GB | 5.0–7.1 | 0.30–0.83 | invalid or hallucinated |

The pinned Prism runtime (b10735) also runs Qwen3-VL. Qwen3-VL 2B on it: 50/50 valid, 9.96 s CPU and 0.67 s CUDA, about 9% slower than upstream. Qwen3-VL 4B on it: 50/50 valid at 0.95 s CUDA, and 15.8 s CPU on a 6-image subset.

## Decision

- **Pinned models.** Mochi pins three photo models, each a GGUF model and a Q8_0 projector verified by size and SHA-256:
  - Qwen3-VL 2B Instruct Q4_K_M, the default for new setups. Official `Qwen/Qwen3-VL-2B-Instruct-GGUF` at revision `52d6c8ff`, Apache-2.0.
  - Qwen3-VL 4B Instruct Q4_K_M, optional "more precise". `Qwen/Qwen3-VL-4B-Instruct-GGUF` at `1cd86afb`, Apache-2.0.
  - Bonsai 27B, kept for existing setups.
- **One runtime.** All three run on the pinned Prism `llama-server` builds already in use. The runtime does not change, so installed runtimes stay valid and Bonsai keeps working. Moving to upstream `llama.cpp` (about 9% faster for Qwen, bundled CUDA libraries on Linux) is left for later, because upstream cannot run Bonsai's Q1_0 weights.
- **Per-model settings.** Each pin carries its image-token cap (512 for Qwen, 1024 for Bonsai), its reference CPU and CUDA rates for Settings, and the GPU memory it needs (3, 4, and 6 GB).
- **Choosing a model.** Settings lists every pinned model. **Download…** on a model's card downloads that model and any missing runtime, then makes it the active model. **Download and set up…** includes the default model only while no pinned model is set up. Without an explicit choice, the active model is the first set-up model in the order Qwen3-VL 2B, Qwen3-VL 4B, Bonsai. Setting up files from a folder pins the model already in use, so a newly found model never takes over silently (plan §6.3).
- **Records.** Migration 0009 limits `model_profiles.kind` to `bonsai` and `custom_gguf`. Every pinned model is stored as kind `bonsai`, meaning "pinned", and the profile id says which model it is. This avoids a table rebuild.
- **Analyses.** They stay keyed by model identity, so Bonsai results remain current until the user re-analyzes. User edits survive either way (plan §6.5).

## Consequences

- A new setup downloads 1.55 GB instead of 4.4 GB. Reference throughput is about 350 images/hour on CPU and 5,300 on CUDA, against 21 and 699 for Bonsai.
- Existing Bonsai users stay on Bonsai until they download another model or choose **Use this model**.
- Question plugins (ADR 0025) keep their Bonsai log-probability cutoffs. Their scores are keyed by model identity, so they re-run for Qwen. Aurora detection is expected to move to the scene pack (ADR 0029). Re-derive the cutoffs if the plugin stays.
- Several models tag night skies as `art-abstract` too often. If that matters, the fix is a `loupe-photo-v4` prompt, not another model.
- Not yet measured natively on Windows. The rates shown in Settings are labelled as coming from the reference computer until this computer measures its own.

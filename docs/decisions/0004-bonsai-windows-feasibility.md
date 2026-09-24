# ADR 0004: Bonsai Windows feasibility evidence

Status: feasibility gate closed by owner decision on 2026-09-24 (see below). No supported configuration is certified.

## Frozen inputs

- Model: [PrismML Bonsai 27B Q1_0](https://huggingface.co/prism-ml/Bonsai-27B-gguf/tree/f10afb355f104535e3e3e98cf7ab7795c72bd292), 3,803,452,480 bytes, SHA-256 `17ef842e47450caeb8eaa3ebfbbab5d2f2278b62b79be107985fb69a2f819aa0`.
- Projector: matching Q8_0 GGUF from the same revision, 629,246,880 bytes, SHA-256 `eb561d41a7bbeb0fcf04883c8af11078ef6cae0a66862a0b68443cfca495269d`.
- Runtime: [PrismML llama.cpp release `prism-b10735-842b188`](https://github.com/PrismML-Eng/llama.cpp/releases/tag/prism-b10735-842b188), source commit `842b1880415d6f508f03b789e5ce70194def7bfd`. Windows x64 CPU ZIP SHA-256 `f0b2b80710fc00a38dfd4c9345c97c928ea3e05114e51654b7dad617bc010615`; Windows x64 CUDA 13.3 ZIP SHA-256 `80e950d34b03a5fc011a5d5aa74a07c7aef58dca0218b6b62ea8fc3177ff1655`; CUDA DLL ZIP SHA-256 `1462a050eb4c684921ba51dcc4cc488a036674c3e73e9945ee705b854808d03e`. The harness checked the downloaded ZIPs and every extracted executable/DLL before launch.
- Prompt/schema: `loupe-photo-v1`, context 8192, maximum output 256 tokens, temperature 0.1, seed 1234, one server slot, 1024 maximum image tokens, direct/non-thinking mode. Tags are trimmed, lowercased, and deduplicated; malformed output is retried once as specified in the plan.
- Corpus: 50 owner-approved proprietary RAW files from two folders, sampled evenly (25 CR2 and 25 ARW), with metadata-free local JPEG previews no larger than 1536 pixels. The private source/preview manifest remains outside the repository; its SHA-256 is `9fd5221fa8fdb55acf38165bc263b7d26fd8fdc3a198be2b5731c4b648d6ac05`. Do not copy photos, model responses, or the mapping into the repository.

## Native Windows observations

The test host runs Windows build 26200 with an AMD Ryzen 7 3700X (16 logical CPUs), 68,614,955,008 bytes of RAM, and an NVIDIA GeForce RTX 5060 Ti with 16,311 MiB reported VRAM, driver 617.14, and compute capability 12.0. These are observations for one host, not minimum requirements for other machines.

| Backend | Result | Median | p95 | Sustained rate | 10,000-image estimate |
|---|---|---:|---:|---:|---:|
| CUDA 13.3 | 50/50 normalized structured results valid; 65/65 model layers and vision projector observed on CUDA0 | 5.101 s | 5.499 s | 699.47 images/hour | 14.30 hours |
| CPU | 50/50 normalized structured results valid with no retries; 0/65 GPU layers, CPU vision path observed | 175.098 s | 186.049 s | 20.54 images/hour | 486.78 hours |

The private CUDA technical report remains outside the repository, SHA-256 `f1bee8a5f374d1317fa39217895001b20a50905975654147fda92f37fefe00ab`; the private CPU technical report has SHA-256 `bd138f1f4d5138e5506722e1f23dcf4834286a5a35a65cf1c35335722a12e0e1`. The CPU run is about 34 times slower than CUDA on this host, and about half the rate its one-image smoke test suggested. The first diagnostic CUDA run rejected several otherwise well-formed outputs solely for duplicate tags. The corrected plan-aligned normalizer yielded 50/50 valid results on the same corpus without changing the prompt or model. The server's default logging omitted layer counts; verbosity 4 provided direct offload and vision-backend evidence.

## CUDA quality review

On 2026-09-24 the owner recorded a single uniform judgment for all 50 CUDA cases (description 2, tags 2, no hallucination) with `review_feasibility_gate.py uniform-score`, not individual per-case scores from the scorecard page. The score file records `"method": "uniform"`, an owner attestation timestamp, and the technical report digest; the summary carries `"scoring_method": "uniform"`. Summary: mean description 2.0, mean tags 2.0, hallucination rate 0.0, `quality_passed` true. Private score file SHA-256 `768947de5242a9b896303c7e11c1452581c72d6d46618c5edb95d1484e0adb47`; private summary SHA-256 `28a37e36997a66b2f91ce89ffc494327cd6c426e38d34a8ea8845e7ccfd7e9ab`. A uniform judgment is weaker evidence than per-case scoring and cannot show per-image failure modes; re-score per case if quality regressions are later suspected or before any public quality claim.

## Prompt revisions

In the owner's CUDA review, the v1 responses were accurate, but categories were repeated. Comparing CPU and CUDA v1 against the photos found:
- `other` was added beside real categories in 41 of 50 cases.
- `interiors` was applied to outdoor city views.
- Tags padded near-duplicates up to the 20-tag maximum: 222 near-duplicate pairs.
- CPU invented people in an abstract light-trail photo, and both backends added unsupported tags such as `telescope`.

Two revisions followed. Both reran the frozen corpus on native CUDA with the same artifacts and settings:

| Prompt | Valid | Median | p95 | Sustained | Near-duplicate tag pairs | Mean tags | Private report SHA-256 |
|---|---|---:|---:|---:|---:|---:|---|
| v1 | 50/50 | 5.101 s | 5.499 s | 699.47/h | 222 | 19.1 | `f1bee8a5…` (above) |
| v2 (category definitions, `other` exclusive) | 50/50 | 5.099 s | 5.596 s | 702.18/h | 163 | 19.2 | `10d65b057d53e43ad9eec5ab2643afc45043213c77b8a333798bfe314488664e` |
| v3 (5–12 tags, narrower `nature`, no guessed species or celestial objects) | 50/50, no retries | 4.486 s | 4.896 s | 797.28/h | 24 | 12.0 | `5f5cec47fb845ca33f41ba28a158d4e9f9d3f12bffe24f8ce91504311b6cb39c` |

What changed:
- **v2** removed `other` and the `interiors` misuse, but added `nature` to city views.
- **v3** fixed that. Categories are now `landscape` 47, `nature` 25 and `architecture` 25, with `nature` absent from city views.

Hallucinations remain in v3, and the prompt did not remove them:
- A satellite streak is called a comet.
- The Milky Way is claimed where a faint cloud may be a Magellanic Cloud.
- A tree is named as a cypress.
- The tags `galaxy`, `silky` and `camping` appear.
- `art-abstract` is added to a few star fields.

These look like limits of the model, not of the prompt. Iterating further on the same 50 images would overfit, so v3 is frozen. The owner still has to score v3; check it on photos outside this corpus before any public quality claim.

## Decision and remaining gates

Keep Windows CPU and CUDA as candidate configurations only. The technical CUDA result does not establish photographic quality, a universal throughput floor, or distributable package support. CUDA quality passed on the owner's uniform judgment above; CPU responses still need owner quality review. RAW preview-generation time must be measured separately. CPU quality review, native package and end-to-end smoke tests, and an explicit default-model decision are still required. No support-matrix row is certified and the inference-dependent application work remains gated.

## Owner decision (2026-09-24)

The owner closed the feasibility gate and unblocked application and UI work:

- **Windows CUDA** passed the technical gate and the owner's quality review. Bonsai 27B Q1_0 with `loupe-photo-v3` is the default model and prompt.
- **Windows CPU** passed the technical gate: 50/50 valid, 20.54 images/hour with `loupe-photo-v1`. The owner declined further CPU quality scoring. CPU remains the required fallback runtime, labeled with its measured rate and shown as quality-unverified. A spot check found more unsupported claims on CPU than on CUDA.
- **Still required before any support row is certified:** native package and end-to-end smoke tests, and RAW preview generation time measured inside the packaged app.

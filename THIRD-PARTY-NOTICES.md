# Third-party notices

Mochi is licensed under the [Apache License 2.0](LICENSE). It builds on the
components below, which keep their own licences. Installers must ship the full
licence texts of everything they bundle (plan §8); this file is the
repository-level summary.

## Compiled into Mochi

| Component | Used by | Licence |
|---|---|---|
| [LibRaw](https://github.com/LibRaw/LibRaw) 0.22.2 (submodule commit `b93f6e45`) | `mochi-preview-worker`, linked statically | CDDL-1.0, chosen from LibRaw's LGPL-2.1 / CDDL-1.0 dual licence (ADR 0006). Includes dcraw, DCB/FBDD (BSD-3-Clause), X3F (BSD), and Adobe DNG SDK 1.4 (MIT) code; see LibRaw's `COPYRIGHT`. |
| [libwebp](https://chromium.googlesource.com/webm/libwebp) via `libwebp-sys` | `mochi-preview-worker` | BSD-3-Clause |
| [zlib](https://zlib.net/) via `libz-sys` | `mochi-preview-worker` | Zlib |
| [SQLite](https://sqlite.org/) via `rusqlite` (bundled) | `mochi-db` | Public domain |
| Rust crates (see `Cargo.lock`) | all crates | MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, CDLA-Permissive-2.0, BSL-1.0, Unlicense, and MPL-2.0 (unmodified `cssparser`, `selectors`, `dtoa-short`, `option-ext`) |
| npm packages shipped in the UI bundle (see `ui/pnpm-lock.yaml`) | `ui` | MIT, Apache-2.0 |
| Extinct-taxon lists from the [Paleobiology Database](https://paleobiodb.org/) (taxa API, retrieved 2026-11-29), used to choose the animal species excluded in `mochi-core/src/animals/species-curation-v1.json` | `mochi-core` | CC-BY-4.0; data courtesy of the Paleobiology Database |

No dependency is under the GPL, the AGPL, or another licence that would
constrain Mochi's own licence. Development-only tools, such as `caniuse-lite`
(CC-BY-4.0), are not shipped.

## Downloaded after user approval

Models and runtimes are not part of the repository or the installer. Mochi
downloads them only after the user approves, verifies each file by size and
SHA-256, and keeps the licence files that come with them.

| Artifact | Licence |
|---|---|
| `llama-server` runtimes built from [PrismML's `llama.cpp` fork](https://github.com/PrismML-Eng/llama.cpp) | MIT |
| NVIDIA CUDA runtime libraries (CUDA runtime builds) | NVIDIA CUDA Toolkit EULA, redistributable components |
| [Qwen3-VL](https://huggingface.co/Qwen) 2B and 4B GGUF models | Apache-2.0 |
| [PrismML Bonsai 27B](https://huggingface.co/prism-ml/Bonsai-27B-gguf) GGUF model | See the model card |
| [ONNX Runtime](https://onnxruntime.ai/) 1.31.1 CPU, unmodified archives mirrored in the `onnxruntime-1.31.1` release of `lambdatauri/mochi-models` | MIT, with Microsoft's `ThirdPartyNotices.txt` |
| SigLIP 2 scene pack (ONNX conversion) | Apache-2.0 |
| Animal pack: MegaDetector v6 `MDV6-apa-rtdetr-c`, BioCLIP 2, TreeOfLife-200M species table | Apache-2.0 / CC-BY-4.0, MIT, CC0; attributions published with the `animal-pack-v1` release (ADR 0029) |

## Test fixtures

Sample photographs in `mochi-vision-worker/tests/fixtures/` come from
scikit-image and are public domain or CC0; see that folder's README.

## Trademarks

Adobe, Lightroom, and Photoshop are trademarks of Adobe Inc. Other product
names are trademarks of their owners. Mochi is not affiliated with or
endorsed by them.

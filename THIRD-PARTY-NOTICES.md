# Third-party notices

Mochi is licensed under the [GNU AGPL v3.0](LICENSE) (ADR 0044). It builds on the
components below, which keep their own licences. Installers must ship the full
licence texts of everything they bundle (plan §8); this file is the
repository-level summary.

## Compiled into Mochi

| Component | Used by | Licence |
|---|---|---|
| [LibRaw](https://github.com/LibRaw/LibRaw) 0.22.2 (submodule commit `b93f6e45`) | `mochi-preview-worker`, linked statically | LGPL-2.1, chosen from LibRaw's LGPL-2.1 / CDDL-1.0 dual licence (ADR 0044; CDDL until then). Includes dcraw, DCB/FBDD (BSD-3-Clause), X3F (BSD), and Adobe DNG SDK 1.4 (MIT) code; see LibRaw's `COPYRIGHT`. |
| [libwebp](https://chromium.googlesource.com/webm/libwebp) via `libwebp-sys` | `mochi-preview-worker` | BSD-3-Clause |
| [zlib](https://zlib.net/) via `libz-sys` | `mochi-preview-worker` | Zlib |
| [SQLite](https://sqlite.org/) via `rusqlite` (bundled) | `mochi-db` | Public domain |
| Rust crates (see `Cargo.lock`) | all crates | MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, CDLA-Permissive-2.0, BSL-1.0, Unlicense, and MPL-2.0 (unmodified `cssparser`, `selectors`, `dtoa-short`, `option-ext`) |
| npm packages shipped in the UI bundle (see `ui/pnpm-lock.yaml`) | `ui` | MIT, Apache-2.0 |
| Extinct-taxon lists from the [Paleobiology Database](https://paleobiodb.org/) (taxa API, retrieved 2026-11-29), used to choose the animal species excluded in `mochi-core/src/animals/species-curation-v1.json` | `mochi-core` | CC-BY-4.0; data courtesy of the Paleobiology Database |

Every component above is compatible with AGPL-3.0: LGPL-2.1 permits
combination with GPLv3-family code, and the MPL-2.0 crates carry no
"Incompatible With Secondary Licenses" notice. Development-only tools, such as `caniuse-lite`
(CC-BY-4.0), are not shipped.

## Downloaded after user approval

Models and runtimes are not part of the repository or the installer. Mochi
downloads them only after the user approves, verifies each file by size and
SHA-256, and keeps the licence files that come with them. The animal pack's
files, licence texts, and NOTICE are published in the `animal-pack-v1` release
of `lambdatauri/mochi-models` (licence review: ADR 0029, gate 3).

| Artifact | Licence |
|---|---|
| `llama-server` runtimes built from [PrismML's `llama.cpp` fork](https://github.com/PrismML-Eng/llama.cpp) | MIT |
| NVIDIA CUDA runtime libraries (CUDA runtime builds) | NVIDIA CUDA Toolkit EULA, redistributable components |
| [Qwen3-VL](https://huggingface.co/Qwen) 2B and 4B GGUF models | Apache-2.0 |
| [PrismML Bonsai 27B](https://huggingface.co/prism-ml/Bonsai-27B-gguf) GGUF model | See the model card |
| [ONNX Runtime](https://onnxruntime.ai/) 1.31.1 CPU, unmodified archives mirrored in the `onnxruntime-1.31.1` release of `lambdatauri/mochi-models` | MIT, with Microsoft's `ThirdPartyNotices.txt` |
| SigLIP 2 ViT-B/16-256 scene pack, ONNX conversion by [onnx-community](https://huggingface.co/onnx-community/siglip2-base-patch16-256-ONNX) of [Google's model](https://huggingface.co/google/siglip2-base-patch16-256) | Apache-2.0 (Google's model card; Google's SigLIP 2 materials are otherwise CC-BY-4.0). Copyright 2025 Google LLC. The conversion states no terms of its own. |
| Animal pack detector: MegaDetector v6 `MDV6-apa-rtdetr-c`, Microsoft AI for Good Lab ([Zenodo 10.5281/zenodo.15398270](https://doi.org/10.5281/zenodo.15398270)), with RT-DETRv2 code by Wenyu Lv et al. | Apache-2.0 (MegaDetector model zoo) and CC-BY-4.0 (Zenodo record); RT-DETRv2 code Apache-2.0 |
| Animal pack classifier: [BioCLIP 2](https://huggingface.co/imageomics/bioclip-2), Imageomics Institute (doi:10.57967/hf/5765) | MIT |
| Animal pack species table: names and BioCLIP 2 text embeddings from [TreeOfLife-200M](https://huggingface.co/datasets/imageomics/TreeOfLife-200M) (doi:10.57967/hf/8980); common names from the GBIF Backbone Taxonomy, GBIF Secretariat (2023), [doi:10.15468/39omei](https://doi.org/10.15468/39omei) | CC0 (TreeOfLife-200M compilation); common names CC-BY-4.0 (GBIF Backbone Taxonomy) |

## Test fixtures

Sample photographs in `mochi-vision-worker/tests/fixtures/` come from
scikit-image and are public domain or CC0; see that folder's README.

## Trademarks

Adobe, Lightroom, and Photoshop are trademarks of Adobe Inc. Other product
names are trademarks of their owners. Mochi is not affiliated with or
endorsed by them.

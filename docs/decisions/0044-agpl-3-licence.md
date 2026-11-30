# ADR 0044: AGPL-3.0 project licence

Status: accepted (owner decision, 2026-11-30). Supersedes ADR 0040; amends ADR 0006 and plan §8.

## Context

Mochi became public under Apache-2.0 on 2026-11-29 (ADR 0040). The owner chose a copyleft licence instead, so that anyone who distributes Mochi or a modified version must publish its source under the same terms. Every commit has a single author, and the repository had no forks when the change was made.

## Decision

- Mochi is licensed under the **GNU Affero General Public License, version 3 only** (`AGPL-3.0-only`). `LICENSE` holds the text, and every Cargo package, `ui/package.json`, and `site/package.json` declare it. "Only" keeps the choice of a later licence version with the owner.
- **LibRaw is used under LGPL-2.1** instead of CDDL-1.0. CDDL is incompatible with the GPL family. LGPL-2.1 permits combination with GPLv3-family code, and because Mochi's complete source is public, users can rebuild the preview worker against a modified LibRaw. Installers ship LibRaw's `LICENSE.LGPL` and `COPYRIGHT`.
- `NOTICE` keeps the attribution and states that versions published before this change stay available under Apache-2.0.
- Every release must be built from a public commit, named in its release notes, so the corresponding source is available (AGPL §6). The LibRaw submodule pins its source.

## Dependency review

- Rust crates: MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, CDLA-Permissive-2.0, BSL-1.0, Unlicense, and MPL-2.0 (`cssparser`, `selectors`, `dtoa-short`, `option-ext`, with no "Incompatible With Secondary Licenses" notice). All are compatible with AGPL-3.0.
- UI bundle: MIT and Apache-2.0.
- Models and runtimes (`llama.cpp`, ONNX Runtime, Qwen3-VL, SigLIP 2, MegaDetector, BioCLIP 2) are downloaded after consent, run in separate processes, and are not distributed with Mochi; the AGPL does not extend to them.
- The Lightroom Classic plug-in is Mochi's own Lua code running inside Lightroom (ADR 0030). If outside contributors join, add an explicit permission for that use.

## Consequences

- The 0.5.0 Windows build of 2026-11-26 and the source published under Apache-2.0 before this change remain usable under Apache-2.0 by anyone who obtained them.
- Closed-source redistribution of Mochi is no longer possible. The network clause (§13) matters only if someone offers a modified Mochi to users over a network.
- To keep the option of relicensing, outside contributions need a contributor agreement that grants the owner that right.

# ADR 0040: Apache-2.0 project licence

Status: superseded by ADR 0044 (AGPL-3.0) on 2026-11-30. Accepted (owner decision, 2026-11-29). Amends plan §8.

## Context

Mochi had no declared licence. Every commit has a single author, so the owner can choose freely. A licence review of the dependencies found:

- Rust crates: permissive licences, plus MPL-2.0 for four crates used unmodified. No GPL or AGPL.
- UI bundle: MIT and Apache-2.0 only; the one CC-BY-4.0 package (`caniuse-lite`) is a development tool.
- LibRaw is statically linked into the preview worker and is dual-licensed LGPL-2.1 / CDDL-1.0 (ADR 0006).
- Models and runtimes are downloaded after consent and are not distributed in the repository or installer.

## Decision

- Mochi is licensed under the Apache License 2.0. `LICENSE` holds the text, `NOTICE` the attribution, and every Cargo package and `ui/package.json` declare `Apache-2.0`.
- Mochi uses LibRaw under **CDDL-1.0**. CDDL's file-level copyleft allows static linking into an Apache-2.0 executable, as long as LibRaw's source stays available and its notices ship with the binary. LGPL-2.1 with static linking would also require distributing relinkable objects.
- `THIRD-PARTY-NOTICES.md` summarizes the components Mochi compiles in or downloads.

## Consequences

- Others may use, modify, and sell Mochi under Apache-2.0. Releases published under it cannot be withdrawn from that licence; later versions could be relicensed only while the owner holds all copyrights, so outside contributions would need a contributor agreement to keep that option.
- Before the first public binary, the installer must include `LICENSE`, `NOTICE`, LibRaw's `LICENSE.CDDL` and `COPYRIGHT`, and the full licence texts of bundled crates and npm packages, generated from the lockfiles (plan §8).
- Bonsai 27B's model licence and the animal pack attributions remain to be checked before those artifacts are offered in a release.

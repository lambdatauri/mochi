# ADR 0009: In-app download of the pinned AI files

Status: accepted.

## Context

Setting up AI required the user to find, download, and place five pinned files (model, projector, CPU runtime, CUDA runtime, CUDA libraries) in one folder. The owner wants Loupe to configure itself. The plan (§6.3) calls for consent before large downloads, a disk preflight, and verification before activation, with artifacts pinned by version, source, size, and SHA-256. The signed hosted manifest does not exist yet (ADR 0004).

## Decision

- Each compiled-in pin gains its publisher URL, pinned by Hugging Face revision or GitHub release tag. The SHA-256 remains the only authentication; URLs only locate the bytes.
- Settings offers **Download and set up**. Rust computes the plan (the model unless set up; the CPU runtime on Windows; the CUDA runtime and libraries on Windows with a detected NVIDIA GPU), the total size, and a free-space requirement that includes extracted runtimes. The user approves the listed files, sizes, hosts, and destination before any request is made.
- Downloads go over HTTPS to `<Data>/models`, stream into `.part` files, resume with range requests, and are renamed only after size and SHA-256 match. A mismatching file is deleted, never resumed. The existing folder setup then verifies and installs everything; installed runtime archives are removed and the model stays.
- One download runs at a time on a dedicated thread, can be cancelled, and reports progress events. When the CUDA runtime is installed, the preferred backend switches to CUDA; the CPU runtime stays the fallback.
- Downloads are not persisted jobs: after a restart the user starts again, and finished or partial files are reused.

## Consequences

- `loupe-inference` enables `reqwest` rustls TLS; the frontend still has no network access.
- Replacing the compiled pins with the signed hosted manifest remains future work.

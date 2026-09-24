# ADR 0001: Signed supported-configuration matrix

Status: accepted for implementation, pending native release evidence.

The application will read one versioned support matrix from the signed runtime manifest and bundle an offline snapshot. Rows become certified only after native package and inference smoke tests. Each row binds model/projector revision, prompt, runtime artifact, OS/backend, hardware requirements, run settings, and measured quality and throughput. Linux distribution support uses the same rows.

The app will detect local capabilities, then run a real image probe before activation. Unknown hardware may be probed after user opt-in but remains unverified until a release row is certified. A separate verified CPU runtime is required before GPU activation. Probe outcomes are persisted against the capability and artifact fingerprint; the sustained library processing rate replaces the short probe rate for the UI estimate.

This avoids a universal images/hour threshold and avoids treating a GPU product name as proof of support. The first rows will come from the Windows Bonsai CPU/CUDA feasibility gate and native package tests. No row is certified yet.

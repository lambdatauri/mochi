# ADR 0018: Linux runtimes with the system CUDA toolkit

Status: accepted; Linux CPU and CUDA are unverified until native smoke and quality checks pass.

## Context

The owner runs Mochi on Linux x64 with an NVIDIA GPU and asked for CUDA there. The pinned Prism ML release `prism-b10735-842b188` (source commit `842b1880415d6f508f03b789e5ce70194def7bfd`, ADR 0004) also publishes Linux x64 builds:

- CPU: `llama-prism-b10735-842b188-bin-ubuntu-x64.tar.gz`, 17,380,722 bytes, SHA-256 `f97eb58e365e4a2dadaf4c1eabbc45a4cc30a055d141abc10e533d88267f3008`.
- CUDA 13.3: `llama-prism-b10735-842b188-bin-linux-cuda-13.3-x64.tar.gz`, 147,328,305 bytes, SHA-256 `a84e28e22f108fb1f9b71bbde01e42fbe4626d2f0519b13394dd1ca0b91e9039`.

Unlike Windows, there is no Linux CUDA library archive. `libggml-cuda.so` needs `libcudart.so.13` and `libcublas.so.13` from the CUDA toolkit and `libcuda.so.1` from the driver. It is compiled for `sm_86`, `sm_89`, `sm_120a`, and `sm_121a`. The binaries need glibc 2.34 or later and `libssl.so.3`, and they find their own libraries through `RUNPATH=$ORIGIN`.

The tarballs keep their files under one top-level folder and include versioned shared-library symlinks (`libllama.so.0 -> libllama.so.0.2.0`) that the loader requires.

## Decision

- Pins gain a `RuntimeTarget` (`WindowsX64`, `LinuxX64`) and a list of system libraries they load. The model and projector have no target. Download plans, folder setup, and the backend options consider only pins for this machine's target.
- The Linux CUDA runtime uses the system CUDA toolkit. Mochi does not download or redistribute NVIDIA libraries on Linux.
- `mochi-platform::missing_system_libraries` checks whether the loader can find a library: an entry for this architecture in `ldconfig -p`, or a file in a `LD_LIBRARY_PATH` directory, which the runtime inherits. The check runs on each request, so installing the toolkit while Mochi is open is noticed.
- CUDA is offered for download and can be selected only when an NVIDIA GPU is detected and none of the pinned libraries are missing. Otherwise the plan and Settings name the missing libraries, and the CPU runtime is the only one offered.
- `.tar.gz` runtimes are extracted flat, like ZIPs. Only regular files, directories, and symlinks are accepted. A symlink target must be a single plain file name that resolves, possibly through other links, to a regular file in the archive. Dangling, cyclic, absolute, and escaping links reject the whole install. Each link is recorded with the hash of the file it leads to, so launches re-verify what it loads. Extracted files keep only the archive's execute bits (`0644 | mode & 0111`).
- The download free-space allowance for extraction rises from two to three times the archive size. The Linux CPU build expands from 17 MB to 43 MB.

## Consequences

- Linux CUDA depends on a toolkit the user installs and updates outside Mochi. If the libraries disappear after setup, the CUDA launch fails and the existing CPU fallback takes over with a banner.
- A distribution whose toolkit is not CUDA 13 cannot use the pinned Linux CUDA build. Pinning the 12.4 or 12.8 builds is a later option.
- Linux packaging, end-to-end tests, and the quality check on a Linux CUDA machine are still required before any Linux row is certified (ADR 0001).

# Build image for the Linux AppImage (AGENTS.md: build on the oldest
# supported glibc/WebKitGTK base). Tauri 2 needs WebKitGTK 4.1, which first
# ships in Ubuntu 22.04 (glibc 2.35); the pinned llama.cpp Linux runtimes
# need glibc 2.34 or later, so 22.04 covers both.
FROM ubuntu:22.04

ARG DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl file git pkg-config patchelf xz-utils \
      libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
      libssl-dev libxdo-dev \
 && rm -rf /var/lib/apt/lists/*

# Toolchains live under /opt so the build can run as the host user; the
# script points CARGO_HOME, HOME and the pnpm store at the mounted target dir.
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo
ENV PATH=/opt/cargo/bin:/opt/node/bin:$PATH

RUN curl -fsSLo /tmp/rustup-init https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init \
 && echo "20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c  /tmp/rustup-init" | sha256sum -c - \
 && chmod +x /tmp/rustup-init \
 && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain 1.93.1 \
 && rm /tmp/rustup-init

RUN curl -fsSLo /tmp/node.tar.xz https://nodejs.org/dist/v24.22.1/node-v24.22.1-linux-x64.tar.xz \
 && echo "6c172a9ab6718f7b801fb5a7bd486af2ee5e32758086a04b84fcce2aa77095e6  /tmp/node.tar.xz" | sha256sum -c - \
 && mkdir /opt/node && tar -xJf /tmp/node.tar.xz -C /opt/node --strip-components=1 \
 && rm /tmp/node.tar.xz \
 && npm install --global pnpm@12.20.0

RUN cargo install tauri-cli --version 2.11.2 --locked \
 && rm -rf /opt/cargo/registry /opt/cargo/git \
 && chmod -R a+rX /opt/rustup /opt/cargo /opt/node

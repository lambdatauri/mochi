#!/usr/bin/env bash
# Build the Linux x64 AppImage in an Ubuntu 22.04 container and print its
# SHA-256 digest. Needs Docker; run from any directory.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
image="mochi-appimage-build:22.04"

if [ ! -f "$repo/mochi-preview-worker/libraw/Makefile.dist" ]; then
  echo "LibRaw sources are missing; run: git submodule update --init --recursive" >&2
  exit 1
fi

docker build -t "$image" "$repo/scripts/linux-appimage"

# Separate target dir: binaries linked against the container's glibc must not
# mix with the host build in target/.
out="target/linux-appimage"
mkdir -p "$repo/$out/home" "$repo/$out/cargo-home"
docker run --rm \
  --user "$(id -u):$(id -g)" \
  -v "$repo:/repo" -w /repo \
  -e HOME="/repo/$out/home" \
  -e CARGO_HOME="/repo/$out/cargo-home" \
  -e CARGO_TARGET_DIR="/repo/$out" \
  -e PATH="/repo/$out/cargo-home/bin:/opt/cargo/bin:/opt/node/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
  -e npm_config_store_dir="/repo/$out/pnpm-store" \
  -e APPIMAGE_EXTRACT_AND_RUN=1 \
  -e NO_STRIP=true \
  "$image" bash -euo pipefail -c '
    triple=x86_64-unknown-linux-gnu
    pnpm --dir ui install --frozen-lockfile
    pnpm --dir ui build
    cargo build --release --locked -p mochi-preview-worker -p mochi-vision-worker
    # Tauri bundles sidecars named with the target triple and installs them
    # beside the mochi binary without it.
    mkdir -p mochi-app/binaries
    for worker in mochi-preview-worker mochi-vision-worker; do
      cp "$CARGO_TARGET_DIR/release/$worker" "mochi-app/binaries/$worker-$triple"
    done
    cd mochi-app
    # Linux bundle settings live in a separate file: as tauri.linux.conf.json
    # they would make every host build of mochi-app require the sidecars.
    cargo tauri build --bundles appimage \
      --config tauri.appimage.conf.json \
      --config "{\"build\":{\"beforeBuildCommand\":\"\"}}"
  '

appimage="$(ls -t "$repo/$out/release/bundle/appimage/"*.AppImage | head -n 1)"
(cd "$(dirname "$appimage")" && sha256sum "$(basename "$appimage")" > "$(basename "$appimage").sha256")
echo "AppImage: $appimage"
cat "$appimage.sha256"

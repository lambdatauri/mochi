#!/usr/bin/env bash
# From WSL: build the frontend here, then the installer with native Windows tools.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
pnpm --dir "$repo/ui" install --frozen-lockfile
pnpm --dir "$repo/ui" build
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$(wslpath -w "$repo/scripts/build-windows-installer.ps1")"

# Build the Windows NSIS installer natively (MSVC). Run from any directory.
# The frontend must already be built into ui/dist (see build-windows-installer.sh).
# Windows PowerShell 5.1 turns native stderr (cargo progress) into errors
# under "Stop"; failures are detected through exit codes instead.
$ErrorActionPreference = "Continue"
$repo = Split-Path -Parent $PSScriptRoot
# A fresh rustup install is not on PATH until the next login.
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "cargo is not installed" }
# Keep Windows artifacts apart from the WSL/Linux build in target/.
$env:CARGO_TARGET_DIR = Join-Path $repo "target\windows"
$triple = "x86_64-pc-windows-msvc"

if (-not (Test-Path (Join-Path $repo "ui\dist\index.html"))) {
    throw "ui\dist is missing; build the frontend first"
}
Push-Location $repo
try {
    cargo build --release --locked -p mochi-preview-worker -p mochi-vision-worker
    if (-not $? -or $LASTEXITCODE -ne 0) { throw "worker build failed" }
    # Tauri bundles sidecars named with the target triple and installs them
    # beside mochi.exe without it.
    $binaries = Join-Path $repo "mochi-app\binaries"
    New-Item -ItemType Directory -Force $binaries | Out-Null
    foreach ($worker in @("mochi-preview-worker", "mochi-vision-worker")) {
        Copy-Item (Join-Path $env:CARGO_TARGET_DIR "release\$worker.exe") `
            (Join-Path $binaries "$worker-$triple.exe") -Force
    }

    Push-Location (Join-Path $repo "mochi-app")
    try {
        # The frontend was built in WSL; skip the Node-based build step here.
        cargo tauri build --target $triple --config '{\"build\":{\"beforeBuildCommand\":\"\"}}'
        if (-not $? -or $LASTEXITCODE -ne 0) { throw "tauri build failed" }
    } finally { Pop-Location }
} finally { Pop-Location }

$installer = Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR "$triple\release\bundle\nsis\*.exe") |
    Sort-Object LastWriteTime | Select-Object -Last 1
Write-Output "Installer: $($installer.FullName)"
Get-FileHash -Algorithm SHA256 $installer.FullName | Format-List

# Run the workspace checks natively on Windows (MSVC).
# Windows PowerShell 5.1 turns native stderr (cargo progress) into errors
# under "Stop"; failures are detected through exit codes instead.
$ErrorActionPreference = "Continue"
$repo = Split-Path -Parent $PSScriptRoot
# A fresh rustup install is not on PATH until the next login.
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "cargo is not installed" }
$env:CARGO_TARGET_DIR = Join-Path $repo "target\windows"
Push-Location $repo
try {
    cargo build --locked -p mochi-preview-worker -p mochi-vision-worker
    if (-not $? -or $LASTEXITCODE -ne 0) { throw "worker build failed" }
    # tauri-build requires the bundled sidecars to exist when mochi-app compiles.
    $binaries = Join-Path $repo "mochi-app\binaries"
    New-Item -ItemType Directory -Force $binaries | Out-Null
    foreach ($worker in @("mochi-preview-worker", "mochi-vision-worker")) {
        Copy-Item (Join-Path $env:CARGO_TARGET_DIR "debug\$worker.exe") `
            (Join-Path $binaries "$worker-x86_64-pc-windows-msvc.exe") -Force
    }
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
    if (-not $? -or $LASTEXITCODE -ne 0) { throw "clippy failed" }
    cargo test --locked --workspace --all-features --no-fail-fast
    if (-not $? -or $LASTEXITCODE -ne 0) { throw "tests failed" }
} finally { Pop-Location }

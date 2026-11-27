# Feasibility gate for Qwen3-VL Instruct 2B and 4B on upstream llama.cpp,
# a candidate fast alternative to Bonsai. Run natively on Windows from any
# directory; it downloads the pinned artifacts, verifies every SHA-256, and
# runs scripts/feasibility_gate.py once per model, backend, and image-token cap.
#
#   powershell -ExecutionPolicy Bypass -File scripts\qwen3vl-gate.ps1 -Images C:\gate\previews
#
# Reports and review files hold private image names and model responses; keep
# -Work outside the repository. Existing reports are skipped, so a stopped run
# resumes where it left off.
param(
    [Parameter(Mandatory = $true)][string]$Images,
    [string]$Work = "C:\gate\qwen3vl",
    [string[]]$Models = @("2B", "4B"),
    [string[]]$Backends = @("cpu", "cuda"),
    [int[]]$ImageTokens = @(512, 1024),
    [string]$PromptVersion = "loupe-photo-v3"
)
$ErrorActionPreference = "Stop"
$gate = Join-Path $PSScriptRoot "feasibility_gate.py"

# llama.cpp b12359 builds the v1.0.0 tag commit (released 2026-11-13).
# The RTX 50 series (sm_120) needs the CUDA 13.5 build, not 12.4.
$runtimeCommit = "b1b770d90d94cad9e9ea5b993bdbc383a522fb28"
$release = "https://github.com/ggml-org/llama.cpp/releases/download/b12359"
$serverSha256 = "38c5affb81c9a8f88f5538c7d11bc445e13bc46a2c6eda05694b8b31a8d45995"
$runtimes = @{
    "cpu.zip"       = @("$release/llama-b12359-bin-win-cpu-x64.zip", 25097509,
                        "837c1655e87df3b66989f4be33a792a1399c785bf259038dc75c900096683e69")
    "cuda.zip"      = @("$release/llama-b12359-bin-win-cuda-13.5-x64.zip", 179546112,
                        "1de9ca1ff408d6e348ea0007c6880ad2393311a02e7799bcde26dc16daef03dd")
    "cuda-dlls.zip" = @("$release/cudart-llama-bin-win-cuda-13.5-x64.zip", 426314199,
                        "c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba")
}
# Official Qwen GGUF repositories (Apache-2.0): Q4_K_M model, Q8_0 projector.
$modelSets = @{
    "2B" = @{
        revision = "52d6c8ffea26cc873ac5ad116f8631268d7eb503"
        model    = @("Qwen3VL-2B-Instruct-Q4_K_M.gguf", 1107409952,
                     "089d75c52f4b7ffc56ba998ffc50aae89fcafc755f9e7208aacca281dca6c2ae")
        mmproj   = @("mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf", 445053216,
                     "f9a68fabba69c3b81e153367b2c7521030b0fa8bb0de400c9599c8e6725f9c82")
    }
    "4B" = @{
        revision = "1cd86afb9a95c410a6038ab3b40d8b578c892266"
        model    = @("Qwen3VL-4B-Instruct-Q4_K_M.gguf", 2497281664,
                     "66358cb18bb6b3b1b6675aa412c7a88ef01d228f481184d13668e5201c730a0a")
        mmproj   = @("mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf", 453974304,
                     "30ba2c7dd3127a4561b6cba9d13d0f711c91bdb38742e2f56d73c8cb596bd06d")
    }
}

function Get-Verified([string]$url, [string]$path, [long]$size, [string]$sha256) {
    if (-not (Test-Path $path) -or (Get-Item $path).Length -ne $size) {
        Write-Host "Downloading $(Split-Path -Leaf $path)"
        # curl.exe ships with Windows 10+ and resumes a partial file.
        & curl.exe --fail --location --continue-at - --output $path $url
        if ($LASTEXITCODE -ne 0) { throw "download failed: $url" }
    }
    if ((Get-Item $path).Length -ne $size) { throw "size mismatch: $path" }
    if ((Get-FileHash -Algorithm SHA256 $path).Hash.ToLower() -ne $sha256) {
        throw "SHA-256 mismatch: $path"
    }
}

function Expand-Fresh([string[]]$archives, [string]$destination) {
    # The gate requires the runtime folder to hold exactly the archive files.
    if (Test-Path $destination) { Remove-Item -Recurse -Force $destination }
    foreach ($archive in $archives) { Expand-Archive -Path $archive -DestinationPath $destination }
}

if (-not (Test-Path $Images)) { throw "image directory not found: $Images" }
$py = Get-Command py -ErrorAction SilentlyContinue
if (-not $py) { throw "Python launcher 'py' is not installed" }
New-Item -ItemType Directory -Force $Work, "$Work\models", "$Work\reports" | Out-Null

foreach ($name in $runtimes.Keys) {
    $entry = $runtimes[$name]
    Get-Verified $entry[0] (Join-Path $Work $name) $entry[1] $entry[2]
}
Expand-Fresh @("$Work\cpu.zip") "$Work\cpu"
Expand-Fresh @("$Work\cuda.zip", "$Work\cuda-dlls.zip") "$Work\cuda"

foreach ($size in $Models) {
    $set = $modelSets[$size]
    if (-not $set) { throw "unknown model size: $size" }
    $base = "https://huggingface.co/Qwen/Qwen3-VL-$size-Instruct-GGUF/resolve/$($set.revision)"
    $modelPath = Join-Path "$Work\models" $set.model[0]
    $mmprojPath = Join-Path "$Work\models" $set.mmproj[0]
    Get-Verified "$base/$($set.model[0])" $modelPath $set.model[1] $set.model[2]
    Get-Verified "$base/$($set.mmproj[0])" $mmprojPath $set.mmproj[1] $set.mmproj[2]

    foreach ($backend in $Backends) {
        foreach ($tokens in $ImageTokens) {
            $label = "qwen3vl-$($size.ToLower())-$backend-$tokens"
            $report = "$Work\reports\$label-report.json"
            if (Test-Path $report) { Write-Host "Skipping $label (report exists)"; continue }
            $arguments = @(
                "-3", $gate,
                "--server", "$Work\$backend\llama-server.exe", "--server-sha256", $serverSha256,
                "--runtime-archive", "$Work\$backend.zip",
                "--runtime-archive-sha256", $runtimes["$backend.zip"][2],
                "--model", $modelPath, "--model-sha256", $set.model[2],
                "--mmproj", $mmprojPath, "--mmproj-sha256", $set.mmproj[2],
                "--runtime-commit", $runtimeCommit,
                "--model-revision", "Qwen/Qwen3-VL-$size-Instruct-GGUF@$($set.revision)",
                "--images", $Images, "--backend", $backend,
                "--prompt-version", $PromptVersion, "--image-max-tokens", $tokens,
                "--output", $report, "--review-output", "$Work\reports\$label-review.json"
            )
            if ($backend -eq "cuda") {
                $arguments += @("--cuda-runtime-archive", "$Work\cuda-dlls.zip",
                                "--cuda-runtime-archive-sha256", $runtimes["cuda-dlls.zip"][2])
            }
            Write-Host "Running $label"
            # Windows PowerShell 5.1 can turn native stderr (progress) into errors.
            $ErrorActionPreference = "Continue"
            & py @arguments | Out-Null
            $ErrorActionPreference = "Stop"
            # Exit code 1 also means "ran but did not pass"; the report says why.
            if (-not (Test-Path $report)) { throw "$label produced no report" }
            $result = Get-Content $report -Raw | ConvertFrom-Json
            Write-Host ("{0}: passed={1} median={2}s p95={3}s {4}/h evidence: {5}" -f $label,
                $result.passed, $result.median_seconds, $result.p95_seconds,
                $result.sustained_images_per_hour, $result.backend_evidence)
        }
    }
}

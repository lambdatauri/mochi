#!/usr/bin/env bash
# Feasibility gate for Qwen3-VL Instruct 2B and 4B on upstream llama.cpp,
# native Linux x64. Linux counterpart of qwen3vl-gate.ps1: downloads the
# pinned artifacts, verifies every SHA-256, and runs feasibility_gate.py once
# per model, backend, and image-token cap.
#
#   scripts/qwen3vl-gate.sh --images ~/gate/previews [--work DIR]
#       [--models "2B 4B"] [--backends "cuda cpu"] [--image-tokens "512 1024"]
#
# Reports and review files hold private image names and model responses; keep
# --work outside the repository. Existing reports are skipped, so a stopped
# run resumes where it left off. The CUDA build bundles cuBLAS and cudart and
# loads them from its own folder (RUNPATH $ORIGIN); only the driver comes from
# the system.
set -euo pipefail

images=""
work="${XDG_DATA_HOME:-$HOME/.local/share}/mochi-gate/qwen3vl"
models="2B 4B"
backends="cuda cpu"
image_tokens="512 1024"
prompt_version="loupe-photo-v3"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --images) images="$2"; shift 2 ;;
        --work) work="$2"; shift 2 ;;
        --models) models="$2"; shift 2 ;;
        --backends) backends="$2"; shift 2 ;;
        --image-tokens) image_tokens="$2"; shift 2 ;;
        --prompt-version) prompt_version="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[[ -d "$images" ]] || { echo "image directory not found: ${images:-<missing --images>}" >&2; exit 2; }
gate="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/feasibility_gate.py"

# llama.cpp b12359 builds the v1.0.0 tag commit (released 2026-11-13).
runtime_commit="b1b770d90d94cad9e9ea5b993bdbc383a522fb28"
release="https://github.com/ggml-org/llama.cpp/releases/download/b12359"
declare -A url size sha server_sha
url[cpu]="$release/llama-b12359-bin-ubuntu-x64.tar.gz"
size[cpu]=23311084
sha[cpu]="0bc1f091e8916102b6d8f2cf944233a620e90a0f856c72d0ce41150c65c2e72e"
server_sha[cpu]="cf07a7d6b6d2c61064105cc0a81360cb5830aacd3d1a949b80eaea3a96fa409f"
url[cuda]="$release/llama-b12359-bin-ubuntu-cuda-13.5-x64.tar.gz"
size[cuda]=178419847
sha[cuda]="9440f417615bed0e191acef03bff0249117d2be74335358265a6d28475a9baf0"
server_sha[cuda]="2085180fafb6a9ddc87f627071c51af8719d1c7ec987e0a1c0d76d5f1ef17538"
url[cudart]="$release/cudart-llama-b12359-bin-ubuntu-cuda-13.5-x64.tar.gz"
size[cudart]=444078822
sha[cudart]="976a9146bb8a487a6ea701224d7fb14b05e494ab3c8f5c1799ffc4e5805d640c"

# Official Qwen GGUF repositories (Apache-2.0): Q4_K_M model, Q8_0 projector.
declare -A revision model model_size model_sha mmproj mmproj_size mmproj_sha
revision[2B]="52d6c8ffea26cc873ac5ad116f8631268d7eb503"
model[2B]="Qwen3VL-2B-Instruct-Q4_K_M.gguf"; model_size[2B]=1107409952
model_sha[2B]="089d75c52f4b7ffc56ba998ffc50aae89fcafc755f9e7208aacca281dca6c2ae"
mmproj[2B]="mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf"; mmproj_size[2B]=445053216
mmproj_sha[2B]="f9a68fabba69c3b81e153367b2c7521030b0fa8bb0de400c9599c8e6725f9c82"
revision[4B]="1cd86afb9a95c410a6038ab3b40d8b578c892266"
model[4B]="Qwen3VL-4B-Instruct-Q4_K_M.gguf"; model_size[4B]=2497281664
model_sha[4B]="66358cb18bb6b3b1b6675aa412c7a88ef01d228f481184d13668e5201c730a0a"
mmproj[4B]="mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf"; mmproj_size[4B]=453974304
mmproj_sha[4B]="30ba2c7dd3127a4561b6cba9d13d0f711c91bdb38742e2f56d73c8cb596bd06d"

get_verified() {  # url path size sha256
    if [[ ! -f "$2" || "$(stat -c %s "$2")" != "$3" ]]; then
        echo "Downloading $(basename "$2")"
        curl --fail --location --continue-at - --output "$2" "$1"
    fi
    [[ "$(stat -c %s "$2")" == "$3" ]] || { echo "size mismatch: $2" >&2; exit 1; }
    echo "$4  $2" | sha256sum --check --quiet
}

expand_fresh() {  # destination archive...
    local destination="$1"; shift
    # The gate requires the runtime folder to hold only verified archive files.
    rm -rf "$destination"; mkdir -p "$destination"
    for archive in "$@"; do tar -xzf "$archive" -C "$destination" --strip-components=1; done
}

mkdir -p "$work/models" "$work/reports"
for name in cpu cuda cudart; do
    get_verified "${url[$name]}" "$work/$name.tar.gz" "${size[$name]}" "${sha[$name]}"
done
expand_fresh "$work/cpu" "$work/cpu.tar.gz"
expand_fresh "$work/cuda" "$work/cuda.tar.gz" "$work/cudart.tar.gz"

for model_size_name in $models; do
    [[ -n "${revision[$model_size_name]:-}" ]] || { echo "unknown model size: $model_size_name" >&2; exit 2; }
    base="https://huggingface.co/Qwen/Qwen3-VL-$model_size_name-Instruct-GGUF/resolve/${revision[$model_size_name]}"
    model_path="$work/models/${model[$model_size_name]}"
    mmproj_path="$work/models/${mmproj[$model_size_name]}"
    get_verified "$base/${model[$model_size_name]}" "$model_path" \
        "${model_size[$model_size_name]}" "${model_sha[$model_size_name]}"
    get_verified "$base/${mmproj[$model_size_name]}" "$mmproj_path" \
        "${mmproj_size[$model_size_name]}" "${mmproj_sha[$model_size_name]}"
    for backend in $backends; do
        for tokens in $image_tokens; do
            label="qwen3vl-${model_size_name,,}-linux-$backend-$tokens"
            report="$work/reports/$label-report.json"
            if [[ -f "$report" ]]; then echo "Skipping $label (report exists)"; continue; fi
            arguments=(
                "$gate"
                --server "$work/$backend/llama-server" --server-sha256 "${server_sha[$backend]}"
                --runtime-archive "$work/$backend.tar.gz" --runtime-archive-sha256 "${sha[$backend]}"
                --model "$model_path" --model-sha256 "${model_sha[$model_size_name]}"
                --mmproj "$mmproj_path" --mmproj-sha256 "${mmproj_sha[$model_size_name]}"
                --runtime-commit "$runtime_commit"
                --model-revision "Qwen/Qwen3-VL-$model_size_name-Instruct-GGUF@${revision[$model_size_name]}"
                --images "$images" --backend "$backend"
                --prompt-version "$prompt_version" --image-max-tokens "$tokens"
                --output "$report" --review-output "$work/reports/$label-review.json"
            )
            if [[ "$backend" == "cuda" ]]; then
                arguments+=(--cuda-runtime-archive "$work/cudart.tar.gz"
                            --cuda-runtime-archive-sha256 "${sha[cudart]}")
            fi
            echo "Running $label"
            # Exit code 1 also means "ran but did not pass"; the report says why.
            python3 -I "${arguments[@]}" > /dev/null || true
            [[ -f "$report" ]] || { echo "$label produced no report" >&2; exit 1; }
            python3 -I - "$report" "$label" <<'EOF'
import json, sys
r = json.load(open(sys.argv[1]))
print(f"{sys.argv[2]}: passed={r['passed']} median={r['median_seconds']}s "
      f"p95={r['p95_seconds']}s {r['sustained_images_per_hour']}/h "
      f"evidence: {r['backend_evidence']}")
EOF
        done
    done
done

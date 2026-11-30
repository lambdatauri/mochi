//! Pinned model and runtime artifacts, verification, and runtime installation.
//!
//! Until the signed support manifest is hosted (plan §6.3), the pins are
//! compiled in from the feasibility evidence in ADR 0004. Nothing is ever
//! executed or loaded unless its SHA-256 matches a pin.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ArtifactKind {
    Model,
    Projector,
    /// A `llama-server` build; zero or more `Support` archives extract beside it.
    Runtime,
    Support,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Backend {
    Cpu,
    Cuda,
}

impl Backend {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cpu" => Some(Self::Cpu),
            "cuda" => Some(Self::Cuda),
            _ => None,
        }
    }
}

/// The operating system and architecture a runtime build runs on.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RuntimeTarget {
    WindowsX64,
    LinuxX64,
}

impl RuntimeTarget {
    /// The target of this build, or `None` where no runtime is pinned.
    #[must_use]
    pub const fn current() -> Option<Self> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Self::WindowsX64)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Self::LinuxX64)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PinnedArtifact {
    pub id: &'static str,
    pub kind: ArtifactKind,
    /// Runtimes and their support archives belong to one backend.
    pub backend: Option<Backend>,
    /// Where a runtime or support archive runs; `None` for the model files,
    /// which are the same everywhere.
    pub target: Option<RuntimeTarget>,
    /// Shared libraries the runtime loads from the system instead of
    /// shipping them, such as the CUDA toolkit on Linux (ADR 0018).
    pub system_libraries: &'static [&'static str],
    /// The publisher's file name, used to find the file in a folder.
    pub file_name: &'static str,
    pub byte_length: u64,
    pub sha256: &'static str,
    pub description: &'static str,
    /// Where the publisher serves this exact file, pinned by repository
    /// revision or release tag. Only the SHA-256 authenticates what arrives.
    pub url: &'static str,
}

/// One pinned photo model: a GGUF model and its vision projector, run on
/// the pinned `llama-server` runtimes (plan §6.1, ADR 0037).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelPin {
    /// The model profile id recorded in SQLite.
    pub profile_id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Identity used to key analyses (plan §6.4).
    pub identity: &'static str,
    /// Catalog ids of the model and projector files.
    pub model_id: &'static str,
    pub projector_id: &'static str,
    /// The `--image-max-tokens` cap the model was measured with.
    pub image_max_tokens: u32,
    /// Sustained rates on the reference computer, shown until this
    /// computer has measured its own (ADR 0004, ADR 0037).
    pub reference_cpu_images_per_hour: u32,
    pub reference_cuda_images_per_hour: u32,
    /// GPU memory the model and projector need, with headroom.
    pub min_cuda_vram_bytes: u64,
}

impl ModelPin {
    /// The pinned model and projector files.
    #[must_use]
    pub fn files(&self) -> [&'static PinnedArtifact; 2] {
        let find = |id| {
            CATALOG
                .iter()
                .find(|artifact| artifact.id == id)
                .expect("every model file is pinned in the catalog")
        };
        [find(self.model_id), find(self.projector_id)]
    }

    /// Bytes of the model and projector together.
    #[must_use]
    pub fn byte_length(&self) -> u64 {
        self.files()
            .iter()
            .map(|artifact| artifact.byte_length)
            .sum()
    }

    /// Whether `artifact` is this model's model or projector file.
    #[must_use]
    pub fn owns(&self, artifact: &PinnedArtifact) -> bool {
        artifact.id == self.model_id || artifact.id == self.projector_id
    }
}

/// Identity of Bonsai 27B, the first default model, used to key analyses.
pub const BONSAI_MODEL_IDENTITY: &str =
    "prism-ml/Bonsai-27B-gguf@f10afb355f104535e3e3e98cf7ab7795c72bd292:Q1_0+mmproj-Q8_0";

/// The default photo model for new setups (ADR 0037).
pub const DEFAULT_MODEL_PROFILE_ID: &str = "qwen3vl-2b-q4_k_m";

const GIB: u64 = 1024 * 1024 * 1024;

/// The pinned photo models, in order of preference when none is chosen.
pub const MODELS: [ModelPin; 3] = [
    ModelPin {
        profile_id: DEFAULT_MODEL_PROFILE_ID,
        name: "Qwen3-VL 2B",
        description: "Default photo model: fast on CPU and GPU. Descriptions, 5–12 tags, and up to 3 categories per image.",
        identity: "Qwen/Qwen3-VL-2B-Instruct-GGUF@52d6c8ffea26cc873ac5ad116f8631268d7eb503:Q4_K_M+mmproj-Q8_0",
        model_id: "qwen3vl-2b-q4_k_m",
        projector_id: "qwen3vl-2b-mmproj-q8_0",
        image_max_tokens: 512,
        reference_cpu_images_per_hour: 350,
        reference_cuda_images_per_hour: 5_300,
        min_cuda_vram_bytes: 3 * GIB,
    },
    ModelPin {
        profile_id: "qwen3vl-4b-q4_k_m",
        name: "Qwen3-VL 4B",
        description: "More precise descriptions and categories; about 1.5 times slower. Best with an NVIDIA GPU.",
        identity: "Qwen/Qwen3-VL-4B-Instruct-GGUF@1cd86afb9a95c410a6038ab3b40d8b578c892266:Q4_K_M+mmproj-Q8_0",
        model_id: "qwen3vl-4b-q4_k_m",
        projector_id: "qwen3vl-4b-mmproj-q8_0",
        image_max_tokens: 512,
        reference_cpu_images_per_hour: 220,
        reference_cuda_images_per_hour: 3_700,
        min_cuda_vram_bytes: 4 * GIB,
    },
    ModelPin {
        profile_id: "bonsai-27b-q1_0",
        name: "Bonsai 27B",
        description: "The first photo model. Much slower: about 15 times on CPU and 7 times on GPU.",
        identity: BONSAI_MODEL_IDENTITY,
        model_id: "bonsai-27b-q1_0",
        projector_id: "bonsai-27b-mmproj-q8_0",
        image_max_tokens: 1024,
        reference_cpu_images_per_hour: 21,
        reference_cuda_images_per_hour: 699,
        min_cuda_vram_bytes: 6 * GIB,
    },
];

/// The pinned model with profile id `id`.
#[must_use]
pub fn model_pin(id: &str) -> Option<&'static ModelPin> {
    MODELS.iter().find(|model| model.profile_id == id)
}

/// The model files of every pinned model and the runtimes they share.
pub const CATALOG: [PinnedArtifact; 11] = [
    PinnedArtifact {
        id: "qwen3vl-2b-q4_k_m",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "Qwen3VL-2B-Instruct-Q4_K_M.gguf",
        byte_length: 1_107_409_952,
        sha256: "089d75c52f4b7ffc56ba998ffc50aae89fcafc755f9e7208aacca281dca6c2ae",
        description: "Qwen3-VL 2B model (Q4_K_M)",
        url: "https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct-GGUF/resolve/52d6c8ffea26cc873ac5ad116f8631268d7eb503/Qwen3VL-2B-Instruct-Q4_K_M.gguf",
    },
    PinnedArtifact {
        id: "qwen3vl-2b-mmproj-q8_0",
        kind: ArtifactKind::Projector,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf",
        byte_length: 445_053_216,
        sha256: "f9a68fabba69c3b81e153367b2c7521030b0fa8bb0de400c9599c8e6725f9c82",
        description: "Qwen3-VL 2B vision projector (Q8_0)",
        url: "https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct-GGUF/resolve/52d6c8ffea26cc873ac5ad116f8631268d7eb503/mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf",
    },
    PinnedArtifact {
        id: "qwen3vl-4b-q4_k_m",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
        byte_length: 2_497_281_664,
        sha256: "66358cb18bb6b3b1b6675aa412c7a88ef01d228f481184d13668e5201c730a0a",
        description: "Qwen3-VL 4B model (Q4_K_M)",
        url: "https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct-GGUF/resolve/1cd86afb9a95c410a6038ab3b40d8b578c892266/Qwen3VL-4B-Instruct-Q4_K_M.gguf",
    },
    PinnedArtifact {
        id: "qwen3vl-4b-mmproj-q8_0",
        kind: ArtifactKind::Projector,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf",
        byte_length: 453_974_304,
        sha256: "30ba2c7dd3127a4561b6cba9d13d0f711c91bdb38742e2f56d73c8cb596bd06d",
        description: "Qwen3-VL 4B vision projector (Q8_0)",
        url: "https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct-GGUF/resolve/1cd86afb9a95c410a6038ab3b40d8b578c892266/mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf",
    },
    PinnedArtifact {
        id: "bonsai-27b-q1_0",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "Bonsai-27B-Q1_0.gguf",
        byte_length: 3_803_452_480,
        sha256: "17ef842e47450caeb8eaa3ebfbbab5d2f2278b62b79be107985fb69a2f819aa0",
        description: "Bonsai 27B model (Q1_0)",
        url: "https://huggingface.co/prism-ml/Bonsai-27B-gguf/resolve/f10afb355f104535e3e3e98cf7ab7795c72bd292/Bonsai-27B-Q1_0.gguf",
    },
    PinnedArtifact {
        id: "bonsai-27b-mmproj-q8_0",
        kind: ArtifactKind::Projector,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "Bonsai-27B-mmproj-Q8_0.gguf",
        byte_length: 629_246_880,
        sha256: "eb561d41a7bbeb0fcf04883c8af11078ef6cae0a66862a0b68443cfca495269d",
        description: "Bonsai vision projector (Q8_0)",
        url: "https://huggingface.co/prism-ml/Bonsai-27B-gguf/resolve/f10afb355f104535e3e3e98cf7ab7795c72bd292/Bonsai-27B-mmproj-Q8_0.gguf",
    },
    PinnedArtifact {
        id: "prism-b10735-win-cpu-x64",
        kind: ArtifactKind::Runtime,
        backend: Some(Backend::Cpu),
        target: Some(RuntimeTarget::WindowsX64),
        system_libraries: &[],
        file_name: "llama-prism-b10735-842b188-bin-win-cpu-x64.zip",
        byte_length: 19_030_039,
        sha256: "f0b2b80710fc00a38dfd4c9345c97c928ea3e05114e51654b7dad617bc010615",
        description: "llama.cpp runtime for CPU",
        url: "https://github.com/PrismML-Eng/llama.cpp/releases/download/prism-b10735-842b188/llama-prism-b10735-842b188-bin-win-cpu-x64.zip",
    },
    PinnedArtifact {
        id: "prism-b10735-win-cuda-13.3-x64",
        kind: ArtifactKind::Runtime,
        backend: Some(Backend::Cuda),
        target: Some(RuntimeTarget::WindowsX64),
        system_libraries: &[],
        file_name: "llama-prism-b10735-842b188-bin-win-cuda-13.3-x64.zip",
        byte_length: 146_021_367,
        sha256: "80e950d34b03a5fc011a5d5aa74a07c7aef58dca0218b6b62ea8fc3177ff1655",
        description: "llama.cpp runtime for NVIDIA CUDA",
        url: "https://github.com/PrismML-Eng/llama.cpp/releases/download/prism-b10735-842b188/llama-prism-b10735-842b188-bin-win-cuda-13.3-x64.zip",
    },
    PinnedArtifact {
        id: "cudart-win-cuda-13.3-x64",
        kind: ArtifactKind::Support,
        backend: Some(Backend::Cuda),
        target: Some(RuntimeTarget::WindowsX64),
        system_libraries: &[],
        file_name: "cudart-llama-bin-win-cuda-13.3-x64.zip",
        byte_length: 390_970_417,
        sha256: "1462a050eb4c684921ba51dcc4cc488a036674c3e73e9945ee705b854808d03e",
        description: "NVIDIA CUDA runtime libraries",
        url: "https://github.com/PrismML-Eng/llama.cpp/releases/download/prism-b10735-842b188/cudart-llama-bin-win-cuda-13.3-x64.zip",
    },
    PinnedArtifact {
        id: "prism-b10735-linux-cpu-x64",
        kind: ArtifactKind::Runtime,
        backend: Some(Backend::Cpu),
        target: Some(RuntimeTarget::LinuxX64),
        system_libraries: &[],
        file_name: "llama-prism-b10735-842b188-bin-ubuntu-x64.tar.gz",
        byte_length: 17_380_722,
        sha256: "f97eb58e365e4a2dadaf4c1eabbc45a4cc30a055d141abc10e533d88267f3008",
        description: "llama.cpp runtime for CPU",
        url: "https://github.com/PrismML-Eng/llama.cpp/releases/download/prism-b10735-842b188/llama-prism-b10735-842b188-bin-ubuntu-x64.tar.gz",
    },
    PinnedArtifact {
        id: "prism-b10735-linux-cuda-13.3-x64",
        kind: ArtifactKind::Runtime,
        backend: Some(Backend::Cuda),
        target: Some(RuntimeTarget::LinuxX64),
        // The Linux build ships no CUDA libraries; it uses the system toolkit.
        system_libraries: &["libcudart.so.13", "libcublas.so.13"],
        file_name: "llama-prism-b10735-842b188-bin-linux-cuda-13.3-x64.tar.gz",
        byte_length: 147_328_305,
        sha256: "a84e28e22f108fb1f9b71bbde01e42fbe4626d2f0519b13394dd1ca0b91e9039",
        description: "llama.cpp runtime for NVIDIA CUDA",
        url: "https://github.com/PrismML-Eng/llama.cpp/releases/download/prism-b10735-842b188/llama-prism-b10735-842b188-bin-linux-cuda-13.3-x64.tar.gz",
    },
];

/// The scene pack's files (plan §6.7, ADR 0029): the image encoder and the
/// ONNX Runtime CPU build for each target. Kept apart from [`CATALOG`] so
/// the photo model's setup never downloads them. If onnx-community removes the model,
/// an identical copy is archived and can be served under the same hash.
pub const SCENE_CATALOG: [PinnedArtifact; 3] = [
    PinnedArtifact {
        id: "siglip2-base-patch16-256-onnx",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "vision_model.onnx",
        byte_length: 371_992_072,
        sha256: "f5cb16728a704703f05516ded628397e11dbca4de2eb5db04b0c0bcee988aa7a",
        description: "SigLIP 2 scene model (ONNX)",
        url: "https://huggingface.co/onnx-community/siglip2-base-patch16-256-ONNX/resolve/d1114256522a37ffa257a0a58017348ab0058db2/onnx/vision_model.onnx",
    },
    // Microsoft's release URLs for ONNX Runtime stopped resolving in November
    // 2026; these are byte-identical mirrors (same size and SHA-256) in the
    // immutable `onnxruntime-1.31.1` release of lambdatauri/mochi-models.
    PinnedArtifact {
        id: "onnxruntime-1.31.1-win-x64",
        kind: ArtifactKind::Runtime,
        backend: Some(Backend::Cpu),
        target: Some(RuntimeTarget::WindowsX64),
        system_libraries: &[],
        file_name: "onnxruntime-win-x64-1.31.1.zip",
        byte_length: 82_929_944,
        sha256: "5869e26bb25314375f2d5ef1877e3ea06b1543d6c710e6e4a1ec2f7177ab4b2c",
        description: "ONNX Runtime for CPU",
        url: "https://github.com/lambdatauri/mochi-models/releases/download/onnxruntime-1.31.1/onnxruntime-win-x64-1.31.1.zip",
    },
    PinnedArtifact {
        id: "onnxruntime-1.31.1-linux-x64",
        kind: ArtifactKind::Runtime,
        backend: Some(Backend::Cpu),
        target: Some(RuntimeTarget::LinuxX64),
        system_libraries: &[],
        file_name: "onnxruntime-linux-x64-1.31.1.tgz",
        byte_length: 11_413_655,
        sha256: "c849e36a1ef3e22d4ff217b9d1ce4a3cf5b9467b975610913ae959ad5b16bdc9",
        description: "ONNX Runtime for CPU",
        url: "https://github.com/lambdatauri/mochi-models/releases/download/onnxruntime-1.31.1/onnxruntime-linux-x64-1.31.1.tgz",
    },
];

/// The animal pack's files (ADR 0029), built by
/// `scripts/build_animal_pack.py` from pinned upstream releases and published
/// as an immutable release of `lambdatauri/mochi-models`, because no upstream
/// publishes them in a form ONNX Runtime can run. It runs on the scene pack's
/// ONNX Runtime, so it pins no runtime of its own.
pub const ANIMAL_CATALOG: [PinnedArtifact; 4] = [
    PinnedArtifact {
        id: "megadetector-v6-apa-rtdetr-c-onnx",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "detector.onnx",
        byte_length: 80_351_225,
        sha256: "c0eaebcd8d83ee15b7e0a5d64644216c77546597a31316c49158e1beabb025f5",
        description: "MegaDetector v6 animal detector (ONNX)",
        url: "https://github.com/lambdatauri/mochi-models/releases/download/animal-pack-v1/detector.onnx",
    },
    PinnedArtifact {
        id: "bioclip-2-image-f16-onnx",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "bioclip2-image.onnx",
        byte_length: 608_746_749,
        sha256: "d00c15a5899ca963953d9659900433c180e7cdff93bf5d003c8c2539cffa025c",
        description: "BioCLIP 2 species model (ONNX)",
        url: "https://github.com/lambdatauri/mochi-models/releases/download/animal-pack-v1/bioclip2-image.onnx",
    },
    PinnedArtifact {
        id: "animal-species-v1-names",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "species-v1.json",
        byte_length: 8_243_110,
        sha256: "d226920cb96b04e36e4968cd907b64400aaa17d4320874b22984c04cf7c9f06f",
        description: "Animal species names",
        url: "https://github.com/lambdatauri/mochi-models/releases/download/animal-pack-v1/species-v1.json",
    },
    PinnedArtifact {
        id: "animal-species-v1-vectors",
        kind: ArtifactKind::Model,
        backend: None,
        target: None,
        system_libraries: &[],
        file_name: "species-v1.f16",
        byte_length: 122_088_960,
        sha256: "63445c13aabb5ad5003a6589ecbb9fb4e9741695f45a928e652853f1dd85e0fe",
        description: "Animal species table",
        url: "https://github.com/lambdatauri/mochi-models/releases/download/animal-pack-v1/species-v1.f16",
    },
];

/// The ONNX Runtime library inside the pinned archive for `target`, which
/// the vision worker loads.
#[must_use]
pub const fn scene_runtime_library(target: RuntimeTarget) -> &'static str {
    match target {
        RuntimeTarget::WindowsX64 => "onnxruntime-win-x64-1.31.1/lib/onnxruntime.dll",
        RuntimeTarget::LinuxX64 => "onnxruntime-linux-x64-1.31.1/lib/libonnxruntime.so.1.31.1",
    }
}

/// The only members taken from the pinned ONNX Runtime archive for
/// `target`: the library, its licence, and its third-party notices.
const fn scene_runtime_members(target: RuntimeTarget) -> [&'static str; 3] {
    match target {
        RuntimeTarget::WindowsX64 => [
            scene_runtime_library(target),
            "onnxruntime-win-x64-1.31.1/LICENSE",
            "onnxruntime-win-x64-1.31.1/ThirdPartyNotices.txt",
        ],
        RuntimeTarget::LinuxX64 => [
            scene_runtime_library(target),
            "onnxruntime-linux-x64-1.31.1/LICENSE",
            "onnxruntime-linux-x64-1.31.1/ThirdPartyNotices.txt",
        ],
    }
}

/// The file name the scene runtime's library is installed under.
#[must_use]
pub fn scene_runtime_library_file(target: RuntimeTarget) -> &'static str {
    let path = scene_runtime_library(target);
    path.rsplit('/').next().unwrap_or(path)
}

/// Install the scene pack's ONNX Runtime from its verified archive into
/// `destination`, which must not exist yet. Only the library, licence, and
/// notices are taken, each by its exact pinned path, and written flat
/// under their file names; anything else in the archive is ignored. Like
/// [`install_runtime`], extraction is staged and renamed into place.
pub fn install_scene_runtime(
    archive: &Path,
    target: RuntimeTarget,
    destination: &Path,
) -> Result<Vec<InstalledFile>, ArtifactError> {
    let parent = destination.parent().ok_or(ArtifactError::InvalidArchive)?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    let members = scene_runtime_members(target);
    let result = (|| {
        fs::create_dir(&staging)?;
        let mut files = Vec::new();
        let mut take = |member: &str, entry: &mut dyn Read| -> Result<(), ArtifactError> {
            let name = member.rsplit('/').next().unwrap_or(member);
            // The library must stay loadable; notices are plain files.
            write_entry(entry, &staging, Path::new(name), Some(0o644), &mut files)
        };
        match target {
            RuntimeTarget::WindowsX64 => {
                let mut zip = zip::ZipArchive::new(File::open(archive)?)
                    .map_err(|_| ArtifactError::InvalidArchive)?;
                for member in members {
                    let mut entry = zip
                        .by_name(member)
                        .map_err(|_| ArtifactError::InvalidArchive)?;
                    take(member, &mut entry)?;
                }
            }
            RuntimeTarget::LinuxX64 => {
                let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
                for entry in tar.entries().map_err(|_| ArtifactError::InvalidArchive)? {
                    let mut entry = entry.map_err(|_| ArtifactError::InvalidArchive)?;
                    if !entry.header().entry_type().is_file() {
                        continue;
                    }
                    let path = entry
                        .path()
                        .map_err(|_| ArtifactError::InvalidArchive)?
                        .to_string_lossy()
                        .into_owned();
                    if let Some(member) = members.iter().find(|member| **member == path) {
                        take(member, &mut entry)?;
                    }
                }
            }
        }
        if files.len() != members.len() {
            return Err(ArtifactError::InvalidArchive);
        }
        fs::rename(&staging, destination)?;
        files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        Ok(files)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// The scene pack's pinned files that belong on `target`.
pub fn scene_catalog_for(
    target: Option<RuntimeTarget>,
) -> impl Iterator<Item = &'static PinnedArtifact> {
    SCENE_CATALOG
        .iter()
        .filter(move |artifact| artifact.runs_on(target))
}

impl PinnedArtifact {
    /// Whether this file belongs on `target`; the model files belong everywhere.
    #[must_use]
    pub fn runs_on(&self, target: Option<RuntimeTarget>) -> bool {
        self.target.is_none() || self.target == target
    }
}

/// The pinned files that belong on `target`.
pub fn catalog_for(target: Option<RuntimeTarget>) -> impl Iterator<Item = &'static PinnedArtifact> {
    CATALOG
        .iter()
        .filter(move |artifact| artifact.runs_on(target))
}

/// System libraries the `backend` runtime for `target` needs, if any.
#[must_use]
pub fn system_libraries(
    target: Option<RuntimeTarget>,
    backend: Backend,
) -> &'static [&'static str] {
    catalog_for(target)
        .find(|artifact| {
            artifact.kind == ArtifactKind::Runtime && artifact.backend == Some(backend)
        })
        .map_or(&[], |artifact| artifact.system_libraries)
}

#[must_use]
pub fn pinned(id: &str) -> Option<&'static PinnedArtifact> {
    CATALOG.iter().find(|artifact| artifact.id == id)
}

#[derive(Debug, Error)]
pub enum ArtifactError {
    #[error("could not read the file: {0}")]
    Io(#[from] io::Error),
    #[error("the file does not match the expected artifact")]
    Mismatch,
    #[error("verification was cancelled")]
    Cancelled,
    #[error("the archive is invalid or unsafe")]
    InvalidArchive,
    #[error("the archive has no llama-server executable")]
    MissingServer,
}

/// Streamed SHA-256 of a file, with cumulative-byte progress.
pub fn sha256_file(
    path: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<String, ArtifactError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    let mut total = 0_u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ArtifactError::Cancelled);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
        progress(total);
    }
    Ok(hex(&hasher.finalize()))
}

/// Check size first (cheap), then the full hash.
pub fn verify(
    path: &Path,
    artifact: &PinnedArtifact,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<(), ArtifactError> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() != artifact.byte_length {
        return Err(ArtifactError::Mismatch);
    }
    if sha256_file(path, cancel, progress)? == artifact.sha256 {
        Ok(())
    } else {
        Err(ArtifactError::Mismatch)
    }
}

/// One installed file and its hash, recorded so launches can re-verify it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledFile {
    /// `/`-separated path inside the runtime directory.
    pub relative_path: String,
    pub sha256: String,
}

/// Extract verified archives into `destination`, which must not exist yet.
/// Extraction goes to a sibling temporary directory first and is renamed
/// into place, so a failed install leaves nothing behind.
pub fn install_runtime(
    archives: &[&Path],
    destination: &Path,
) -> Result<Vec<InstalledFile>, ArtifactError> {
    let parent = destination.parent().ok_or(ArtifactError::InvalidArchive)?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        fs::create_dir(&staging)?;
        let mut files = Vec::new();
        for archive in archives {
            extract(archive, &staging, &mut files)?;
        }
        let server = server_file_name();
        if !files.iter().any(|file| file.relative_path == server) {
            return Err(ArtifactError::MissingServer);
        }
        fs::rename(&staging, destination)?;
        files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        Ok(files)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Verify every recorded file of an installed runtime before launching it.
pub fn verify_installed(
    directory: &Path,
    files: &[InstalledFile],
    cancel: &AtomicBool,
) -> Result<(), ArtifactError> {
    for file in files {
        let path = file
            .relative_path
            .split('/')
            .fold(directory.to_path_buf(), |path, segment| path.join(segment));
        if sha256_file(&path, cancel, &mut |_| {})? != file.sha256 {
            return Err(ArtifactError::Mismatch);
        }
    }
    Ok(())
}

#[must_use]
pub fn server_file_name() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

fn extract(
    archive: &Path,
    destination: &Path,
    files: &mut Vec<InstalledFile>,
) -> Result<(), ArtifactError> {
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with(".tar.gz") {
        extract_tar_gz(archive, destination, files)
    } else {
        extract_zip(archive, destination, files)
    }
}

fn extract_zip(
    archive: &Path,
    destination: &Path,
    files: &mut Vec<InstalledFile>,
) -> Result<(), ArtifactError> {
    let mut zip =
        zip::ZipArchive::new(File::open(archive)?).map_err(|_| ArtifactError::InvalidArchive)?;
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|_| ArtifactError::InvalidArchive)?;
        if entry.is_dir() {
            continue;
        }
        // Reject absolute paths, `..`, and anything else that could escape.
        let Some(relative) = entry.enclosed_name() else {
            return Err(ArtifactError::InvalidArchive);
        };
        if entry.is_symlink() {
            return Err(ArtifactError::InvalidArchive);
        }
        let Some(name) = flat_name(&relative)? else {
            continue;
        };
        let mode = entry.unix_mode();
        write_entry(&mut entry, destination, &name, mode, files)?;
    }
    Ok(())
}

/// Linux runtime archives keep their files under one top-level folder and
/// give each shared library versioned symlinks (`libllama.so.0` and so on),
/// which the loader needs. Links may only name another file of the archive.
fn extract_tar_gz(
    archive: &Path,
    destination: &Path,
    files: &mut Vec<InstalledFile>,
) -> Result<(), ArtifactError> {
    let invalid = |_| ArtifactError::InvalidArchive;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    let mut links = Vec::new();
    for entry in tar.entries().map_err(invalid)? {
        let mut entry = entry.map_err(invalid)?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        let path = entry.path().map_err(invalid)?.into_owned();
        let Some(name) = flat_name(&path)? else {
            continue;
        };
        if kind.is_file() {
            let mode = entry.header().mode().ok();
            write_entry(&mut entry, destination, &name, mode, files)?;
        } else if kind.is_symlink() {
            let target = entry
                .link_name()
                .map_err(invalid)?
                .ok_or(ArtifactError::InvalidArchive)?
                .into_owned();
            links.push((name, plain_name(&target)?));
        } else {
            return Err(ArtifactError::InvalidArchive);
        }
    }
    install_links(destination, &links, files)
}
/// The file name an archive entry is installed under. Runtime archives are
/// flattened, so a support archive's files land beside the server. `None`
/// for entries without a name; an error for paths that could escape.
fn flat_name(path: &Path) -> Result<Option<PathBuf>, ArtifactError> {
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(ArtifactError::InvalidArchive);
    }
    Ok(path.file_name().map(PathBuf::from))
}

/// A symlink target, which must be one plain file name in the same folder.
fn plain_name(path: &Path) -> Result<PathBuf, ArtifactError> {
    let mut components = path.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(name)), None) => Ok(PathBuf::from(name)),
        _ => Err(ArtifactError::InvalidArchive),
    }
}

fn write_entry(
    entry: &mut dyn Read,
    destination: &Path,
    name: &Path,
    mode: Option<u32>,
    files: &mut Vec<InstalledFile>,
) -> Result<(), ArtifactError> {
    let target: PathBuf = destination.join(name);
    if target.symlink_metadata().is_ok() {
        return Err(ArtifactError::InvalidArchive);
    }
    let mut output = File::create(&target)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 256 * 1024];
    loop {
        let read = entry.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        io::Write::write_all(&mut output, &buffer[..read])?;
    }
    output.sync_all()?;
    set_mode(&target, mode)?;
    files.push(InstalledFile {
        relative_path: name.to_string_lossy().into_owned(),
        sha256: hex(&hasher.finalize()),
    });
    Ok(())
}

/// Keep the archive's execute bits; nothing becomes group- or world-writable.
#[cfg(unix)]
fn set_mode(path: &Path, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = 0o644 | (mode.unwrap_or(0) & 0o111);
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: Option<u32>) -> io::Result<()> {
    Ok(())
}

/// Create each link once every regular file is in place. A link must end,
/// possibly through other links, at a regular file of the same archive; it is
/// recorded with that file's hash, so launches re-verify what it loads.
fn install_links(
    destination: &Path,
    links: &[(PathBuf, PathBuf)],
    files: &mut Vec<InstalledFile>,
) -> Result<(), ArtifactError> {
    let targets: HashMap<&Path, &Path> = links
        .iter()
        .map(|(name, target)| (name.as_path(), target.as_path()))
        .collect();
    let hashes: HashMap<String, String> = files
        .iter()
        .map(|file| (file.relative_path.clone(), file.sha256.clone()))
        .collect();
    for (name, target) in links {
        let mut resolved = target.as_path();
        for _ in 0..=links.len() {
            match targets.get(resolved) {
                Some(next) => resolved = next,
                None => break,
            }
        }
        let Some(sha256) = hashes.get(resolved.to_string_lossy().as_ref()) else {
            // Dangling, cyclic, or pointing at something that was not installed.
            return Err(ArtifactError::InvalidArchive);
        };
        let path = destination.join(name);
        if path.symlink_metadata().is_ok() {
            return Err(ArtifactError::InvalidArchive);
        }
        symlink(target, &path)?;
        files.push(InstalledFile {
            relative_path: name.to_string_lossy().into_owned(),
            sha256: sha256.clone(),
        });
    }
    Ok(())
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "runtime archives with links are only installed on Unix",
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            use std::fmt::Write;
            write!(text, "{byte:02x}").expect("writing to String cannot fail");
            text
        })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::sync::atomic::AtomicBool;

    use super::{
        ArtifactError, ArtifactKind, Backend, CATALOG, PinnedArtifact, RuntimeTarget, catalog_for,
        install_runtime, server_file_name, sha256_file, system_libraries, verify, verify_installed,
    };

    fn zip_with(path: &std::path::Path, entries: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, bytes) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    enum TarEntry<'a> {
        File(&'a str, &'a [u8], u32),
        Link(&'a str, &'a str),
        Directory(&'a str),
    }

    fn tar_gz_with(path: &std::path::Path, entries: &[TarEntry<'_>]) {
        let encoder = flate2::write::GzEncoder::new(
            fs::File::create(path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(encoder);
        for entry in entries {
            let mut header = tar::Header::new_gnu();
            match entry {
                TarEntry::File(name, bytes, mode) => {
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_size(bytes.len() as u64);
                    header.set_mode(*mode);
                    builder.append_data(&mut header, name, *bytes).unwrap();
                }
                TarEntry::Link(name, target) => {
                    header.set_entry_type(tar::EntryType::Symlink);
                    header.set_size(0);
                    builder.append_link(&mut header, name, target).unwrap();
                }
                TarEntry::Directory(name) => {
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_size(0);
                    header.set_mode(0o755);
                    builder.append_data(&mut header, name, &[][..]).unwrap();
                }
            }
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn the_scene_runtime_takes_only_its_three_files() {
        use super::{install_scene_runtime, scene_runtime_library_file};
        let directory = tempfile::tempdir().unwrap();
        let root = "onnxruntime-linux-x64-1.31.1";
        let archive = directory.path().join("onnxruntime-linux-x64-1.31.1.tgz");
        tar_gz_with(
            &archive,
            &[
                TarEntry::Directory("onnxruntime-linux-x64-1.31.1/lib"),
                TarEntry::File(
                    &format!("{root}/lib/libonnxruntime.so.1.31.1"),
                    b"library",
                    0o755,
                ),
                TarEntry::Link(
                    &format!("{root}/lib/libonnxruntime.so"),
                    "libonnxruntime.so.1.31.1",
                ),
                TarEntry::File(&format!("{root}/LICENSE"), b"MIT", 0o644),
                TarEntry::File(&format!("{root}/ThirdPartyNotices.txt"), b"notices", 0o644),
                TarEntry::File(
                    &format!("{root}/include/onnxruntime_c_api.h"),
                    b"header",
                    0o644,
                ),
            ],
        );
        let destination = directory.path().join("runtimes/onnxruntime");
        let files = install_scene_runtime(&archive, RuntimeTarget::LinuxX64, &destination).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "LICENSE",
                "ThirdPartyNotices.txt",
                "libonnxruntime.so.1.31.1"
            ]
        );
        assert_eq!(
            fs::read(destination.join(scene_runtime_library_file(RuntimeTarget::LinuxX64)))
                .unwrap(),
            b"library"
        );
        assert!(!destination.join("onnxruntime_c_api.h").exists());
        assert!(verify_installed(&destination, &files, &AtomicBool::new(false)).is_ok());
    }

    #[test]
    fn a_scene_runtime_archive_without_its_library_installs_nothing() {
        use super::install_scene_runtime;
        let directory = tempfile::tempdir().unwrap();
        let archive = directory.path().join("onnxruntime-win-x64-1.31.1.zip");
        zip_with(
            &archive,
            &[
                ("onnxruntime-win-x64-1.31.1/LICENSE", b"MIT"),
                (
                    "onnxruntime-win-x64-1.31.1/ThirdPartyNotices.txt",
                    b"notices",
                ),
                ("onnxruntime-win-x64-1.31.1/lib/other.dll", b"not it"),
            ],
        );
        let destination = directory.path().join("runtimes/onnxruntime");
        assert!(matches!(
            install_scene_runtime(&archive, RuntimeTarget::WindowsX64, &destination),
            Err(ArtifactError::InvalidArchive)
        ));
        assert!(!destination.exists());
        let leftovers = fs::read_dir(directory.path().join("runtimes"))
            .unwrap()
            .count();
        assert_eq!(leftovers, 0, "the staging folder is removed");
    }

    /// The pinned Microsoft archives themselves:
    /// `MOCHI_SCENE_ARCHIVES=<folder with both> cargo test -p mochi-inference -- --ignored`.
    #[test]
    #[ignore = "needs MOCHI_SCENE_ARCHIVES with the pinned ONNX Runtime archives"]
    fn the_pinned_onnx_runtime_archives_install() {
        use super::{SCENE_CATALOG, install_scene_runtime, scene_runtime_library_file};
        let folder = std::path::PathBuf::from(std::env::var_os("MOCHI_SCENE_ARCHIVES").unwrap());
        let output = tempfile::tempdir().unwrap();
        for target in [RuntimeTarget::WindowsX64, RuntimeTarget::LinuxX64] {
            let artifact = SCENE_CATALOG
                .iter()
                .find(|a| a.target == Some(target))
                .unwrap();
            let archive = folder.join(artifact.file_name);
            verify(&archive, artifact, &AtomicBool::new(false), &mut |_| {}).unwrap();
            let destination = output.path().join(artifact.id);
            let files = install_scene_runtime(&archive, target, &destination).unwrap();
            assert_eq!(files.len(), 3, "{target:?}");
            assert!(
                destination
                    .join(scene_runtime_library_file(target))
                    .is_file()
            );
        }
    }

    #[test]
    fn the_scene_catalog_is_separate_and_complete() {
        use super::{SCENE_CATALOG, scene_catalog_for, scene_runtime_library};
        assert!(
            SCENE_CATALOG
                .iter()
                .all(|artifact| artifact.sha256.len() == 64)
        );
        // The photo model's setup never sees scene files, and ids never collide.
        for scene in &SCENE_CATALOG {
            assert!(CATALOG.iter().all(|artifact| artifact.id != scene.id));
            assert!(catalog_for(scene.target).all(|artifact| artifact.id != scene.id));
        }
        for target in [RuntimeTarget::WindowsX64, RuntimeTarget::LinuxX64] {
            let files: Vec<_> = scene_catalog_for(Some(target)).map(|a| a.kind).collect();
            assert_eq!(
                files,
                [ArtifactKind::Model, ArtifactKind::Runtime],
                "{target:?}"
            );
            let runtime = scene_catalog_for(Some(target))
                .find(|a| a.kind == ArtifactKind::Runtime)
                .unwrap();
            let folder = runtime
                .file_name
                .trim_end_matches(".zip")
                .trim_end_matches(".tgz");
            assert!(scene_runtime_library(target).starts_with(folder));
        }
    }

    #[test]
    fn the_animal_catalog_is_separate_and_pinned() {
        use super::{ANIMAL_CATALOG, SCENE_CATALOG};
        let mut ids = std::collections::BTreeSet::new();
        for artifact in &ANIMAL_CATALOG {
            assert_eq!(artifact.sha256.len(), 64);
            assert!(artifact.target.is_none() && artifact.kind == ArtifactKind::Model);
            assert!(artifact.url.ends_with(artifact.file_name));
            assert!(ids.insert(artifact.id));
            assert!(
                CATALOG
                    .iter()
                    .chain(&SCENE_CATALOG)
                    .all(|other| other.id != artifact.id)
            );
        }
    }

    /// Downloads the published animal pack (about 0.82 GB) and verifies it:
    /// `MOCHI_ANIMAL_DOWNLOADS=/dir cargo test -p mochi-inference
    /// animal_pack_downloads -- --ignored`.
    #[test]
    #[ignore = "downloads the animal pack; set MOCHI_ANIMAL_DOWNLOADS"]
    fn the_published_animal_pack_downloads_and_verifies() {
        use super::ANIMAL_CATALOG;
        let folder = std::path::PathBuf::from(
            std::env::var_os("MOCHI_ANIMAL_DOWNLOADS").expect("set MOCHI_ANIMAL_DOWNLOADS"),
        );
        let downloader = crate::Downloader::new("Mochi-test").unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        for artifact in &ANIMAL_CATALOG {
            let path = downloader
                .fetch(artifact, &folder, &cancel, &mut |_, _| {})
                .unwrap_or_else(|error| panic!("{}: {error}", artifact.id));
            assert_eq!(std::fs::metadata(path).unwrap().len(), artifact.byte_length);
        }
    }

    #[test]
    fn catalog_pins_every_gate_artifact() {
        assert_eq!(CATALOG.len(), 11);
        assert!(CATALOG.iter().all(|artifact| artifact.sha256.len() == 64));
        for target in [RuntimeTarget::WindowsX64, RuntimeTarget::LinuxX64] {
            let runtimes: Vec<_> = catalog_for(Some(target))
                .filter(|artifact| artifact.kind == ArtifactKind::Runtime)
                .filter_map(|artifact| artifact.backend)
                .collect();
            assert_eq!(runtimes, [Backend::Cpu, Backend::Cuda], "{target:?}");
        }
        // Without a pinned runtime, only the model files apply.
        assert!(catalog_for(None).all(|artifact| artifact.target.is_none()));
        assert_eq!(
            system_libraries(Some(RuntimeTarget::LinuxX64), Backend::Cuda),
            ["libcudart.so.13", "libcublas.so.13"]
        );
        assert!(system_libraries(Some(RuntimeTarget::WindowsX64), Backend::Cuda).is_empty());
        assert!(system_libraries(Some(RuntimeTarget::LinuxX64), Backend::Cpu).is_empty());
    }

    #[test]
    fn every_model_pins_its_own_two_files() {
        use super::{DEFAULT_MODEL_PROFILE_ID, MODELS, model_pin};
        assert_eq!(MODELS[0].profile_id, DEFAULT_MODEL_PROFILE_ID);
        let mut owned = Vec::new();
        for model in &MODELS {
            let [file, projector] = model.files();
            assert_eq!(file.kind, ArtifactKind::Model, "{}", model.profile_id);
            assert_eq!(
                projector.kind,
                ArtifactKind::Projector,
                "{}",
                model.profile_id
            );
            assert!(
                file.url.contains(file.file_name) && projector.url.contains(projector.file_name)
            );
            assert_eq!(
                model.byte_length(),
                file.byte_length + projector.byte_length
            );
            assert_eq!(model_pin(model.profile_id), Some(model));
            owned.extend([file.id, projector.id]);
        }
        // Every model file in the catalog belongs to exactly one model.
        let model_files: Vec<_> = CATALOG
            .iter()
            .filter(|artifact| artifact.target.is_none())
            .map(|artifact| artifact.id)
            .collect();
        owned.sort_unstable();
        let mut expected = model_files.clone();
        expected.sort_unstable();
        assert_eq!(owned, expected);
        assert_eq!(
            model_pin("bonsai-27b-q1_0").unwrap().identity,
            super::BONSAI_MODEL_IDENTITY
        );
        assert!(model_pin("custom").is_none());
    }

    #[test]
    fn verification_checks_length_and_hash() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("model.gguf");
        fs::write(&path, b"abc").unwrap();
        let cancel = AtomicBool::new(false);
        let digest = sha256_file(&path, &cancel, &mut |_| {}).unwrap();
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let leaked: &'static str = Box::leak(digest.into_boxed_str());
        let mut artifact = PinnedArtifact {
            byte_length: 3,
            sha256: leaked,
            ..CATALOG[0]
        };
        assert!(verify(&path, &artifact, &cancel, &mut |_| {}).is_ok());
        artifact.byte_length = 4;
        assert!(matches!(
            verify(&path, &artifact, &cancel, &mut |_| {}),
            Err(ArtifactError::Mismatch)
        ));
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            sha256_file(&path, &cancelled, &mut |_| {}),
            Err(ArtifactError::Cancelled)
        ));
    }

    #[test]
    fn runtimes_install_atomically_and_reverify() {
        let directory = tempfile::tempdir().unwrap();
        let server = directory.path().join("server.zip");
        let support = directory.path().join("support.zip");
        zip_with(
            &server,
            &[(server_file_name(), b"server"), ("ggml.dll", b"g")],
        );
        zip_with(&support, &[("cudart.dll", b"c")]);
        let destination = directory.path().join("runtimes/cuda");
        let files = install_runtime(&[&server, &support], &destination).unwrap();
        assert_eq!(files.len(), 3);
        let cancel = AtomicBool::new(false);
        verify_installed(&destination, &files, &cancel).unwrap();
        fs::write(destination.join("ggml.dll"), b"tampered").unwrap();
        assert!(matches!(
            verify_installed(&destination, &files, &cancel),
            Err(ArtifactError::Mismatch)
        ));
        // Installing over an existing runtime is refused.
        assert!(install_runtime(&[&server], &destination).is_err());
    }

    #[test]
    fn unsafe_or_incomplete_archives_are_rejected_without_leftovers() {
        let directory = tempfile::tempdir().unwrap();
        let escaping = directory.path().join("escape.zip");
        zip_with(
            &escaping,
            &[("../evil.dll", b"x"), (server_file_name(), b"s")],
        );
        let destination = directory.path().join("runtimes/cpu");
        assert!(matches!(
            install_runtime(&[&escaping], &destination),
            Err(ArtifactError::InvalidArchive)
        ));
        let no_server = directory.path().join("noserver.zip");
        zip_with(&no_server, &[("ggml.dll", b"x")]);
        assert!(matches!(
            install_runtime(&[&no_server], &destination),
            Err(ArtifactError::MissingServer)
        ));
        assert!(!destination.exists());
        let leftovers = fs::read_dir(directory.path().join("runtimes"))
            .unwrap()
            .count();
        assert_eq!(leftovers, 0);
        assert!(!directory.path().join("evil.dll").exists());
    }

    #[test]
    #[cfg(unix)]
    fn linux_archives_install_flat_with_their_library_links() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let archive = directory.path().join("runtime.tar.gz");
        tar_gz_with(
            &archive,
            &[
                TarEntry::Directory("./"),
                TarEntry::Directory("llama/"),
                TarEntry::File("llama/llama-server", b"server", 0o775),
                TarEntry::File("llama/libllama.so.0.2.0", b"lib", 0o644),
                TarEntry::Link("llama/libllama.so", "libllama.so.0"),
                TarEntry::Link("llama/libllama.so.0", "libllama.so.0.2.0"),
            ],
        );
        let destination = directory.path().join("runtimes/cpu");
        let files = install_runtime(&[&archive], &destination).unwrap();
        let names: Vec<&str> = files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "libllama.so",
                "libllama.so.0",
                "libllama.so.0.2.0",
                "llama-server"
            ]
        );
        // Links are recorded with the hash of the library they lead to.
        assert_eq!(files[0].sha256, files[2].sha256);
        assert_eq!(fs::read(destination.join("libllama.so")).unwrap(), b"lib");
        assert_eq!(
            fs::read_link(destination.join("libllama.so.0")).unwrap(),
            std::path::Path::new("libllama.so.0.2.0")
        );
        let mode = |name: &str| {
            fs::metadata(destination.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("llama-server"), 0o755);
        assert_eq!(mode("libllama.so.0.2.0"), 0o644);
        let cancel = AtomicBool::new(false);
        verify_installed(&destination, &files, &cancel).unwrap();
        fs::write(destination.join("libllama.so.0.2.0"), b"tampered").unwrap();
        assert!(matches!(
            verify_installed(&destination, &files, &cancel),
            Err(ArtifactError::Mismatch)
        ));
    }

    #[test]
    #[cfg(unix)]
    fn links_that_escape_or_dangle_are_rejected_without_leftovers() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("runtimes/cpu");
        let cases: [&[TarEntry<'_>]; 4] = [
            &[
                TarEntry::File("llama/llama-server", b"s", 0o755),
                TarEntry::Link("llama/libevil.so", "../../outside.so"),
            ],
            &[
                TarEntry::File("llama/llama-server", b"s", 0o755),
                TarEntry::Link("llama/libevil.so", "/etc/passwd"),
            ],
            &[
                TarEntry::File("llama/llama-server", b"s", 0o755),
                TarEntry::Link("llama/libmissing.so", "libmissing.so.0"),
            ],
            &[
                TarEntry::File("llama/llama-server", b"s", 0o755),
                TarEntry::Link("llama/liba.so", "libb.so"),
                TarEntry::Link("llama/libb.so", "liba.so"),
            ],
        ];
        for (index, entries) in cases.iter().enumerate() {
            let archive = directory.path().join(format!("case{index}.tar.gz"));
            tar_gz_with(&archive, entries);
            assert!(
                matches!(
                    install_runtime(&[&archive], &destination),
                    Err(ArtifactError::InvalidArchive)
                ),
                "case {index}"
            );
            assert!(!destination.exists());
        }
        let leftovers = fs::read_dir(directory.path().join("runtimes"))
            .unwrap()
            .count();
        assert_eq!(leftovers, 0);
    }
}

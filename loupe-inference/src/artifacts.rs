//! Pinned model and runtime artifacts, verification, and runtime installation.
//!
//! Until the signed support manifest is hosted (plan §6.3), the pins are
//! compiled in from the feasibility evidence in ADR 0004. Nothing is ever
//! executed or loaded unless its SHA-256 matches a pin.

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PinnedArtifact {
    pub id: &'static str,
    pub kind: ArtifactKind,
    /// Runtimes and their support archives belong to one backend.
    pub backend: Option<Backend>,
    /// The publisher's file name, used to find the file in a folder.
    pub file_name: &'static str,
    pub byte_length: u64,
    pub sha256: &'static str,
    pub description: &'static str,
    /// Where the publisher serves this exact file, pinned by repository
    /// revision or release tag. Only the SHA-256 authenticates what arrives.
    pub url: &'static str,
}

/// Identity of the default model used to key analyses (plan §6.4).
pub const BONSAI_MODEL_IDENTITY: &str =
    "prism-ml/Bonsai-27B-gguf@f10afb355f104535e3e3e98cf7ab7795c72bd292:Q1_0+mmproj-Q8_0";

pub const CATALOG: [PinnedArtifact; 5] = [
    PinnedArtifact {
        id: "bonsai-27b-q1_0",
        kind: ArtifactKind::Model,
        backend: None,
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
        file_name: "cudart-llama-bin-win-cuda-13.3-x64.zip",
        byte_length: 390_970_417,
        sha256: "1462a050eb4c684921ba51dcc4cc488a036674c3e73e9945ee705b854808d03e",
        description: "NVIDIA CUDA runtime libraries",
        url: "https://github.com/PrismML-Eng/llama.cpp/releases/download/prism-b10735-842b188/cudart-llama-bin-win-cuda-13.3-x64.zip",
    },
];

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
        if entry.is_symlink()
            || relative
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(ArtifactError::InvalidArchive);
        }
        // Runtime archives are flat; keep only the file name so a support
        // archive's files land beside the server.
        let Some(name) = relative.file_name() else {
            continue;
        };
        let target: PathBuf = destination.join(name);
        if target.exists() {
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
        files.push(InstalledFile {
            relative_path: name.to_string_lossy().into_owned(),
            sha256: hex(&hasher.finalize()),
        });
    }
    Ok(())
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
        ArtifactError, ArtifactKind, CATALOG, PinnedArtifact, install_runtime, server_file_name,
        sha256_file, verify, verify_installed,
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

    #[test]
    fn catalog_pins_every_gate_artifact() {
        assert_eq!(CATALOG.len(), 5);
        assert!(CATALOG.iter().all(|artifact| artifact.sha256.len() == 64));
        assert_eq!(
            CATALOG
                .iter()
                .filter(|artifact| artifact.kind == ArtifactKind::Runtime)
                .count(),
            2
        );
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
}

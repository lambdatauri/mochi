//! Set up AI from files the user already has: find pinned artifacts in a
//! folder, verify every one, reference the model where it is, and install
//! runtimes under the cache. Nothing unverified is recorded or run.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::artifacts::{
    self, ArtifactError, ArtifactKind, Backend, CATALOG, InstalledFile, PinnedArtifact,
    RuntimeTarget,
};
use crate::service::{InstalledRuntime, runtime_directory};

/// A pinned artifact found by name in the chosen folder, not yet verified.
#[derive(Clone, Debug)]
pub struct FoundArtifact {
    pub artifact: &'static PinnedArtifact,
    pub path: PathBuf,
}

/// Files in `folder` whose names match pinned artifacts for this platform.
#[must_use]
pub fn discover(folder: &Path) -> Vec<FoundArtifact> {
    artifacts::catalog_for(RuntimeTarget::current())
        .filter_map(|artifact| {
            let path = folder.join(artifact.file_name);
            path.is_file().then_some(FoundArtifact { artifact, path })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct VerifiedModel {
    pub model: PathBuf,
    pub projector: PathBuf,
}

/// Progress for long verifications and installs.
pub trait SetupProgress {
    fn step(&mut self, description: &str, done: u64, total: u64);
}

impl<F: FnMut(&str, u64, u64)> SetupProgress for F {
    fn step(&mut self, description: &str, done: u64, total: u64) {
        self(description, done, total);
    }
}

fn find(
    found: &[FoundArtifact],
    kind: ArtifactKind,
    backend: Option<Backend>,
) -> Option<&FoundArtifact> {
    found
        .iter()
        .find(|item| item.artifact.kind == kind && item.artifact.backend == backend)
}

fn verified<'a>(
    item: &'a FoundArtifact,
    cancel: &AtomicBool,
    progress: &mut dyn SetupProgress,
) -> Result<&'a FoundArtifact, ArtifactError> {
    let total = item.artifact.byte_length;
    artifacts::verify(&item.path, item.artifact, cancel, &mut |done| {
        progress.step(item.artifact.description, done, total);
    })?;
    Ok(item)
}

/// Verify the model and projector, which stay where the user keeps them.
pub fn verify_model(
    found: &[FoundArtifact],
    cancel: &AtomicBool,
    progress: &mut dyn SetupProgress,
) -> Result<Option<VerifiedModel>, ArtifactError> {
    let (Some(model), Some(projector)) = (
        find(found, ArtifactKind::Model, None),
        find(found, ArtifactKind::Projector, None),
    ) else {
        return Ok(None);
    };
    let model = verified(model, cancel, progress)?;
    let projector = verified(projector, cancel, progress)?;
    Ok(Some(VerifiedModel {
        model: model.path.clone(),
        projector: projector.path.clone(),
    }))
}

/// Verify and install every complete runtime found, replacing none that is
/// already installed. Returns the installed runtimes.
pub fn install_runtimes(
    found: &[FoundArtifact],
    cache_root: &Path,
    already_installed: &[&str],
    cancel: &AtomicBool,
    progress: &mut dyn SetupProgress,
) -> Result<Vec<(&'static PinnedArtifact, InstalledRuntime)>, ArtifactError> {
    let mut installed = Vec::new();
    for runtime in found
        .iter()
        .filter(|item| item.artifact.kind == ArtifactKind::Runtime)
    {
        let backend = runtime
            .artifact
            .backend
            .ok_or(ArtifactError::InvalidArchive)?;
        if already_installed.contains(&runtime.artifact.id) {
            continue;
        }
        let supports: Vec<&FoundArtifact> = found
            .iter()
            .filter(|item| {
                item.artifact.kind == ArtifactKind::Support
                    && item.artifact.backend == Some(backend)
                    && item.artifact.target == runtime.artifact.target
            })
            .collect();
        let required = CATALOG
            .iter()
            .filter(|artifact| {
                artifact.kind == ArtifactKind::Support
                    && artifact.backend == Some(backend)
                    && artifact.target == runtime.artifact.target
            })
            .count();
        if supports.len() < required {
            // Windows CUDA needs its runtime libraries too; skip until they are found.
            continue;
        }
        verified(runtime, cancel, progress)?;
        for support in &supports {
            verified(support, cancel, progress)?;
        }
        let mut archives = vec![runtime.path.as_path()];
        archives.extend(supports.iter().map(|support| support.path.as_path()));
        progress.step("Installing runtime", 0, 1);
        let directory = runtime_directory(cache_root, runtime.artifact.id);
        if directory.exists() {
            // A leftover from an interrupted install that was never recorded.
            std::fs::remove_dir_all(&directory)?;
        }
        let files: Vec<InstalledFile> = artifacts::install_runtime(&archives, &directory)?;
        progress.step("Installing runtime", 1, 1);
        installed.push((
            runtime.artifact,
            InstalledRuntime {
                backend,
                directory,
                files,
            },
        ));
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::discover;
    use crate::artifacts::CATALOG;

    #[test]
    fn discovery_matches_pinned_file_names_only() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(CATALOG[0].file_name), b"not really").unwrap();
        fs::write(directory.path().join("other.gguf"), b"x").unwrap();
        let found = discover(directory.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].artifact.id, CATALOG[0].id);
    }
}

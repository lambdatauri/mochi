//! Local AI analysis: the `loupe-photo-v3` contract, pinned artifacts, and
//! the supervised `llama-server` sidecar (implementation plan §6).
//!
//! `llama.cpp` never runs inside the application process; it is a child
//! process reached over loopback HTTP with a per-launch token.
#![forbid(unsafe_code)]

pub mod analysis;
pub mod artifacts;
pub mod download;
pub mod questions;
pub mod server;
pub mod service;
pub mod setup;

pub use analysis::{Analysis, PROMPT_VERSION};
pub use artifacts::{
    ArtifactError, ArtifactKind, Backend, CATALOG, DEFAULT_MODEL_PROFILE_ID, InstalledFile, MODELS,
    ModelPin, PinnedArtifact, RuntimeTarget, catalog_for, model_pin, system_libraries,
};
pub use download::{DownloadError, Downloader, Stage};
pub use server::{InferenceError, LaunchConfig, LlamaServer};
pub use service::{InferenceService, InferenceSetup, InstalledRuntime, RuntimeStatus};

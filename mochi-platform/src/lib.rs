//! Platform adapters: application directories, lossless path keys, physical
//! file and volume identity, capability detection, and supported-configuration matching.
//!
//! Detection reports what the host exposes; anything it cannot read stays
//! unknown. Matching a support row only decides whether a device is eligible
//! for a local probe. It never certifies a platform: certification comes from
//! native package and inference smoke tests recorded in the signed manifest.

#![forbid(unsafe_code)]

mod accent;
mod browser;
mod capabilities;
mod classify;
mod containment;
mod cpu;
mod editors;
mod file_identity;
mod libraries;
mod lightcraft;
mod lightroom;
mod manifest;
mod mounts;
mod nvidia;
mod paths;
mod process;
mod support;
mod version;
mod volumes;
mod wine_lightroom;

pub use accent::{parse_accent_dword, parse_accent_palette, system_accent_palette};
pub use browser::open_web_page;
pub use capabilities::{
    Architecture, DetectOptions, MemoryInfo, NvidiaProbe, OsFamily, OsInfo, PlatformCapabilities,
    available_memory, available_space, detect,
};
pub use classify::NativeEntryClassifier;
pub use containment::ChildContainment;
pub use cpu::{CpuFeature, CpuFeatures, FeatureState};
pub use editors::{EditorLauncher, PixelEditor, find_editor, open_in_editor};
pub use file_identity::{NativeFileIdentityProvider, filesystem_is_trusted, volume_key};
pub use libraries::missing_system_libraries;
pub use lightcraft::{find_lightcraft, lightcraft_library_dir, start_lightcraft};
pub use lightroom::{LightroomClassicHost, NativeLightroomClassic};
pub use manifest::{
    ArtifactPin, ArtifactRole, Backend, EvidenceKind, EvidenceRecord, EvidenceStatus,
    InvalidSha256Digest, ManifestError, ManifestRow, Measurements, Quality, ReleaseEvidence,
    RowProblem, RunSettings, RuntimePin, SUPPORT_MANIFEST_SCHEMA_VERSION, Sha256Digest,
    SupportManifest, Throughput, verify_support_manifest,
};
pub use nvidia::{
    NVIDIA_PCI_VENDOR_ID, NvidiaGpu, NvidiaSmiError, NvidiaSmiOptions, QueryShape,
    parse_nvidia_smi_csv, query_nvidia_smi,
};
pub use paths::{
    CaseSensitivity, NativePathCodec, NativePlatformPaths, PathKeyError, PlatformPathsError,
    display_path, is_within, key_for_this_platform, path_from_key, path_key, roots_overlap,
};
pub use process::background_command;
pub use support::{
    GpuRequirement, GpuVendor, Incompatibility, MatchOutcome, Requirement, RowMatch, SupportRow,
    SupportStatus, UnverifiedReason, match_row,
};
pub use version::{ComputeCapability, DottedVersion, InvalidVersion, PciDeviceId};
pub use volumes::{VolumeIdentity, mounted_volumes, storage_medium, volume_of};
pub use wine_lightroom::{
    LightroomShortcut, WineLightroomClassic, is_wine_prefix, lightroom_shortcuts,
};

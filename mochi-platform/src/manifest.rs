//! Signed supported-configuration manifest.
//!
//! The manifest is a JSON document signed with an offline Ed25519 minisign
//! key (implementation plan §6.3). The detached minisign signature covers the
//! manifest's exact bytes and is checked before any byte is parsed. Trusted
//! public keys are minisign public-key strings compiled into the application;
//! a key is rotated by shipping a build that trusts both the old and new key.
//! Only prehashed minisign signatures are accepted.
//!
//! A `SupportManifest` can only be obtained through
//! [`verify_support_manifest`], so holding one means it was signed by a
//! trusted key and passed schema validation.
//!
//! Validation enforces the manifest's own consistency, never host support: a
//! `certified` row must carry passed native package and inference evidence
//! plus measurements meeting the quality gate, but whether this host matches
//! the row is decided separately by [`crate::match_row`].

use std::collections::BTreeSet;
use std::fmt;

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::capabilities::OsFamily;
use crate::support::{GpuVendor, SupportRow, SupportStatus};

/// The only manifest schema version this build understands.
pub const SUPPORT_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Quality gate a certified row must meet (implementation plan §6.1).
const MIN_QUALITY_IMAGES: u32 = 50;
const MIN_MEAN_SCORE: f64 = 1.5;
const MAX_HALLUCINATION_RATE: f64 = 0.05;

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("no trusted manifest keys were supplied")]
    NoTrustedKeys,
    #[error("trusted manifest key {index} is not a valid minisign public key")]
    InvalidTrustedKey { index: usize },
    #[error("manifest signature is malformed")]
    MalformedSignature,
    #[error("manifest signature does not verify with any trusted key")]
    SignatureMismatch,
    #[error("manifest JSON is malformed")]
    Malformed(#[source] serde_json::Error),
    #[error("unsupported manifest schema version {found}")]
    UnsupportedSchemaVersion { found: u64 },
    #[error("manifest matrix version must be positive")]
    InvalidMatrixVersion,
    #[error("duplicate support row id {row_id:?}")]
    DuplicateRowId { row_id: String },
    #[error("support row {row_id:?} is invalid: {problem}")]
    InvalidRow { row_id: String, problem: RowProblem },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArtifactRole {
    Model,
    Projector,
    Runtime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EvidenceKind {
    NativePackage,
    InferenceSmoke,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RowProblem {
    #[error("row id is empty")]
    EmptyRowId,
    #[error("{artifact:?} artifact id is empty")]
    EmptyArtifactId { artifact: ArtifactRole },
    #[error("{artifact:?} artifact version is empty")]
    EmptyArtifactVersion { artifact: ArtifactRole },
    #[error("{artifact:?} artifact size must be positive")]
    InvalidArtifactSize { artifact: ArtifactRole },
    #[error("{artifact:?} artifact source URL must be an https URL")]
    InvalidSourceUrl { artifact: ArtifactRole },
    #[error("runtime source commit must be a lowercase hex git object id")]
    InvalidSourceCommit,
    #[error("prompt version is empty")]
    EmptyPromptVersion,
    #[error("{backend} backend is inconsistent with the row's platform requirements")]
    BackendMismatch { backend: Backend },
    #[error("disk requirement {required_bytes} is below the artifact total {artifact_bytes}")]
    DiskRequirementBelowArtifacts {
        required_bytes: u64,
        artifact_bytes: u64,
    },
    #[error("run settings are out of range")]
    InvalidRunSettings,
    #[error("measurements are out of range")]
    InvalidMeasurements,
    #[error("{evidence:?} evidence has a result but no reference")]
    MissingEvidenceReference { evidence: EvidenceKind },
    #[error("certified row lacks passed {evidence:?} evidence")]
    MissingCertificationEvidence { evidence: EvidenceKind },
    #[error("certified row lacks measurements")]
    MissingMeasurements,
    #[error("certified row's measured quality is below the gate")]
    QualityBelowGate,
}

/// Lowercase hex SHA-256 digest.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Digest(String);

impl Sha256Digest {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("invalid SHA-256 digest: expected 64 lowercase hex characters")]
pub struct InvalidSha256Digest;

impl TryFrom<String> for Sha256Digest {
    type Error = InvalidSha256Digest;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() == 64 && is_lowercase_hex(&text) {
            Ok(Self(text))
        } else {
            Err(InvalidSha256Digest)
        }
    }
}

impl From<Sha256Digest> for String {
    fn from(digest: Sha256Digest) -> Self {
        digest.0
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Cpu,
    Cuda,
    Metal,
    Vulkan,
}

impl fmt::Display for Backend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
            Self::Metal => "metal",
            Self::Vulkan => "vulkan",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactPin {
    pub artifact_id: String,
    pub version: String,
    pub sha256: Sha256Digest,
    /// Size of the downloaded file.
    pub size_bytes: u64,
    pub source_url: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimePin {
    pub artifact: ArtifactPin,
    /// Git commit the runtime was built from.
    pub source_commit: String,
    pub backend: Backend,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSettings {
    pub context_tokens: u32,
    pub max_output_tokens: u32,
    pub temperature: f64,
    /// `None` leaves offload to the runtime default.
    pub gpu_layers: Option<u32>,
    /// `None` leaves the thread count to the runtime default.
    pub threads: Option<u32>,
    /// Additional `llama-server` arguments used in the tested configuration.
    pub server_args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Throughput {
    pub image_count: u32,
    /// Ready JPEG preview to validated result.
    pub median_seconds_per_image: f64,
    pub p95_seconds_per_image: f64,
    pub sustained_images_per_hour: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quality {
    pub image_count: u32,
    /// Mean human score on the 0–2 scale.
    pub mean_description_score: f64,
    pub mean_tag_score: f64,
    /// Fraction of images with a hallucination, 0–1.
    pub hallucination_rate: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurements {
    pub throughput: Throughput,
    pub quality: Quality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    NotRun,
    Passed,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRecord {
    pub status: EvidenceStatus,
    /// Locator of the native test report; required once a test has run.
    pub reference: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseEvidence {
    pub native_package: EvidenceRecord,
    pub inference_smoke: EvidenceRecord,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestRow {
    pub support: SupportRow,
    pub model: ArtifactPin,
    pub projector: ArtifactPin,
    pub runtime: RuntimePin,
    pub prompt_version: String,
    pub run_settings: RunSettings,
    /// Free space needed to install and activate the row's artifacts.
    pub disk_requirement_bytes: u64,
    pub measurements: Option<Measurements>,
    pub evidence: ReleaseEvidence,
}

/// A verified, validated manifest. Only [`verify_support_manifest`] creates
/// one; it deliberately implements neither `Deserialize` nor a public
/// constructor, so unsigned JSON cannot become a `SupportManifest`.
///
/// ```compile_fail
/// let _: mochi_platform::SupportManifest = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct SupportManifest {
    schema_version: u32,
    matrix_version: u64,
    rows: Vec<ManifestRow>,
}

impl SupportManifest {
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    /// Monotonic matrix version recorded with capability probes.
    pub fn matrix_version(&self) -> u64 {
        self.matrix_version
    }

    pub fn rows(&self) -> &[ManifestRow] {
        &self.rows
    }
}

/// Verify the minisign `signature` text (the contents of a `.minisig` file)
/// over the exact `manifest_json` bytes with any of `trusted_keys`, then parse
/// and validate the manifest.
///
/// Each trusted key is a minisign public key, either the bare base64 line or
/// the full two-line public-key file. Several keys may be trusted during key
/// rotation.
pub fn verify_support_manifest(
    manifest_json: &[u8],
    signature: &str,
    trusted_keys: &[&str],
) -> Result<SupportManifest, ManifestError> {
    verify_signature(manifest_json, signature, trusted_keys)?;
    parse_manifest(manifest_json)
}

fn verify_signature(
    message: &[u8],
    signature: &str,
    trusted_keys: &[&str],
) -> Result<(), ManifestError> {
    if trusted_keys.is_empty() {
        return Err(ManifestError::NoTrustedKeys);
    }
    let keys = trusted_keys
        .iter()
        .enumerate()
        .map(|(index, text)| {
            parse_trusted_key(text).ok_or(ManifestError::InvalidTrustedKey { index })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let signature = Signature::decode(signature).map_err(|_| ManifestError::MalformedSignature)?;
    // Legacy (non-prehashed) signatures are refused; minisign has produced
    // prehashed signatures by default since 0.10.
    let verified = keys
        .iter()
        .any(|key| key.verify(message, &signature, false).is_ok());
    if verified {
        Ok(())
    } else {
        Err(ManifestError::SignatureMismatch)
    }
}

fn parse_trusted_key(text: &str) -> Option<PublicKey> {
    let text = text.trim();
    let key = if text.contains('\n') {
        PublicKey::decode(text)
    } else {
        PublicKey::from_base64(text)
    };
    key.ok()
}

fn parse_manifest(manifest_json: &[u8]) -> Result<SupportManifest, ManifestError> {
    #[derive(Deserialize)]
    struct SchemaProbe {
        schema_version: u64,
    }

    /// Wire form; converted into a `SupportManifest` only after validation.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawManifest {
        schema_version: u32,
        matrix_version: u64,
        rows: Vec<ManifestRow>,
    }

    let probe: SchemaProbe =
        serde_json::from_slice(manifest_json).map_err(ManifestError::Malformed)?;
    if probe.schema_version != u64::from(SUPPORT_MANIFEST_SCHEMA_VERSION) {
        return Err(ManifestError::UnsupportedSchemaVersion {
            found: probe.schema_version,
        });
    }
    let raw: RawManifest =
        serde_json::from_slice(manifest_json).map_err(ManifestError::Malformed)?;
    let manifest = SupportManifest {
        schema_version: raw.schema_version,
        matrix_version: raw.matrix_version,
        rows: raw.rows,
    };
    manifest.validate()?;
    Ok(manifest)
}

impl SupportManifest {
    fn validate(&self) -> Result<(), ManifestError> {
        if self.matrix_version == 0 {
            return Err(ManifestError::InvalidMatrixVersion);
        }
        let mut row_ids = BTreeSet::new();
        for row in &self.rows {
            let row_id = &row.support.row_id;
            row.validate()
                .map_err(|problem| ManifestError::InvalidRow {
                    row_id: row_id.clone(),
                    problem,
                })?;
            if !row_ids.insert(row_id.as_str()) {
                return Err(ManifestError::DuplicateRowId {
                    row_id: row_id.clone(),
                });
            }
        }
        Ok(())
    }
}

impl ManifestRow {
    fn validate(&self) -> Result<(), RowProblem> {
        if self.support.row_id.trim().is_empty() {
            return Err(RowProblem::EmptyRowId);
        }
        validate_pin(&self.model, ArtifactRole::Model)?;
        validate_pin(&self.projector, ArtifactRole::Projector)?;
        validate_pin(&self.runtime.artifact, ArtifactRole::Runtime)?;
        let commit = &self.runtime.source_commit;
        if !matches!(commit.len(), 40 | 64) || !is_lowercase_hex(commit) {
            return Err(RowProblem::InvalidSourceCommit);
        }
        self.validate_backend()?;
        if self.prompt_version.trim().is_empty() {
            return Err(RowProblem::EmptyPromptVersion);
        }
        let artifact_bytes = [&self.model, &self.projector, &self.runtime.artifact]
            .iter()
            .fold(0u64, |total, pin| total.saturating_add(pin.size_bytes));
        if self.disk_requirement_bytes < artifact_bytes {
            return Err(RowProblem::DiskRequirementBelowArtifacts {
                required_bytes: self.disk_requirement_bytes,
                artifact_bytes,
            });
        }
        validate_run_settings(&self.run_settings)?;
        if let Some(measurements) = &self.measurements {
            validate_measurements(measurements)?;
        }
        validate_evidence(&self.evidence.native_package, EvidenceKind::NativePackage)?;
        validate_evidence(&self.evidence.inference_smoke, EvidenceKind::InferenceSmoke)?;
        if self.support.status == SupportStatus::Certified {
            self.validate_certification()?;
        }
        Ok(())
    }

    fn validate_backend(&self) -> Result<(), RowProblem> {
        let backend = self.runtime.backend;
        let gpu_vendor = self.support.gpu.as_ref().map(|gpu| gpu.vendor);
        let consistent = match backend {
            Backend::Cpu => gpu_vendor.is_none(),
            Backend::Cuda => gpu_vendor == Some(GpuVendor::Nvidia),
            Backend::Metal => self.support.os == OsFamily::Macos && gpu_vendor.is_none(),
            Backend::Vulkan => gpu_vendor.is_some(),
        };
        if consistent {
            Ok(())
        } else {
            Err(RowProblem::BackendMismatch { backend })
        }
    }

    fn validate_certification(&self) -> Result<(), RowProblem> {
        for (record, evidence) in [
            (&self.evidence.native_package, EvidenceKind::NativePackage),
            (&self.evidence.inference_smoke, EvidenceKind::InferenceSmoke),
        ] {
            if record.status != EvidenceStatus::Passed {
                return Err(RowProblem::MissingCertificationEvidence { evidence });
            }
        }
        let Some(measurements) = &self.measurements else {
            return Err(RowProblem::MissingMeasurements);
        };
        let quality = &measurements.quality;
        if quality.image_count < MIN_QUALITY_IMAGES
            || quality.mean_description_score < MIN_MEAN_SCORE
            || quality.mean_tag_score < MIN_MEAN_SCORE
            || quality.hallucination_rate > MAX_HALLUCINATION_RATE
        {
            return Err(RowProblem::QualityBelowGate);
        }
        Ok(())
    }
}

fn validate_pin(pin: &ArtifactPin, artifact: ArtifactRole) -> Result<(), RowProblem> {
    if pin.artifact_id.trim().is_empty() {
        return Err(RowProblem::EmptyArtifactId { artifact });
    }
    if pin.version.trim().is_empty() {
        return Err(RowProblem::EmptyArtifactVersion { artifact });
    }
    if pin.size_bytes == 0 {
        return Err(RowProblem::InvalidArtifactSize { artifact });
    }
    if !is_https_url(&pin.source_url) {
        return Err(RowProblem::InvalidSourceUrl { artifact });
    }
    Ok(())
}

fn validate_run_settings(settings: &RunSettings) -> Result<(), RowProblem> {
    let valid = settings.context_tokens > 0
        && settings.max_output_tokens > 0
        && settings.max_output_tokens <= settings.context_tokens
        && settings.temperature.is_finite()
        && (0.0..=2.0).contains(&settings.temperature)
        && settings.threads != Some(0)
        && settings.server_args.iter().all(|arg| !arg.is_empty());
    if valid {
        Ok(())
    } else {
        Err(RowProblem::InvalidRunSettings)
    }
}

fn validate_measurements(measurements: &Measurements) -> Result<(), RowProblem> {
    let positive = |value: f64| value.is_finite() && value > 0.0;
    let in_range = |value: f64, max: f64| value.is_finite() && (0.0..=max).contains(&value);
    let Throughput {
        image_count,
        median_seconds_per_image: median,
        p95_seconds_per_image: p95,
        sustained_images_per_hour: sustained,
    } = measurements.throughput;
    let quality = &measurements.quality;
    let valid = image_count > 0
        && positive(median)
        && positive(p95)
        && p95 >= median
        && positive(sustained)
        && quality.image_count > 0
        && in_range(quality.mean_description_score, 2.0)
        && in_range(quality.mean_tag_score, 2.0)
        && in_range(quality.hallucination_rate, 1.0);
    if valid {
        Ok(())
    } else {
        Err(RowProblem::InvalidMeasurements)
    }
}

fn validate_evidence(record: &EvidenceRecord, evidence: EvidenceKind) -> Result<(), RowProblem> {
    let has_reference = record
        .reference
        .as_deref()
        .is_some_and(|reference| !reference.trim().is_empty());
    if record.status != EvidenceStatus::NotRun && !has_reference {
        return Err(RowProblem::MissingEvidenceReference { evidence });
    }
    Ok(())
}

fn is_lowercase_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_https_url(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !url.chars().any(|character| character.is_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use minisign::KeyPair;
    use serde_json::Value;

    use super::*;
    use crate::capabilities::Architecture;
    use crate::cpu::CpuFeature;
    use crate::nvidia::NVIDIA_PCI_VENDOR_ID;
    use crate::support::GpuRequirement;
    use crate::version::PciDeviceId;

    const GIB: u64 = 1024 * 1024 * 1024;
    const TEST_DEVICE: PciDeviceId = PciDeviceId {
        vendor_id: NVIDIA_PCI_VENDOR_ID,
        device_id: 0x2684,
    };

    fn keypair() -> KeyPair {
        KeyPair::generate_unencrypted_keypair().unwrap()
    }

    /// Minisign signature file text, as `minisign -S` writes it.
    fn sign(key: &KeyPair, bytes: &[u8]) -> String {
        minisign::sign(
            Some(&key.pk),
            &key.sk,
            Cursor::new(bytes),
            Some("mochi test manifest"),
            None,
        )
        .unwrap()
        .into_string()
    }

    /// Bare base64 public-key line, as compiled into the application.
    fn trusted(key: &KeyPair) -> String {
        key.pk.to_base64()
    }

    fn verify(bytes: &[u8]) -> Result<SupportManifest, ManifestError> {
        let key = keypair();
        verify_support_manifest(bytes, &sign(&key, bytes), &[trusted(&key).as_str()])
    }

    fn replace_line(text: &str, index: usize, replacement: &str) -> String {
        let mut lines: Vec<&str> = text.lines().collect();
        lines[index] = replacement;
        lines.join("\n") + "\n"
    }

    fn pin(artifact_id: &str, size_bytes: u64) -> ArtifactPin {
        ArtifactPin {
            artifact_id: artifact_id.to_owned(),
            version: "test-1".to_owned(),
            sha256: Sha256Digest::try_from("ab".repeat(32)).unwrap(),
            size_bytes,
            source_url: format!("https://example.invalid/{artifact_id}"),
        }
    }

    fn evidence(status: EvidenceStatus) -> EvidenceRecord {
        EvidenceRecord {
            status,
            reference: (status != EvidenceStatus::NotRun)
                .then(|| "https://example.invalid/report".to_owned()),
        }
    }

    fn measurements() -> Measurements {
        Measurements {
            throughput: Throughput {
                image_count: 50,
                median_seconds_per_image: 12.0,
                p95_seconds_per_image: 15.5,
                sustained_images_per_hour: 280.0,
            },
            quality: Quality {
                image_count: 50,
                mean_description_score: 1.7,
                mean_tag_score: 1.6,
                hallucination_rate: 0.02,
            },
        }
    }

    /// Fixture rows only; these describe no real tested configuration.
    fn candidate_row(row_id: &str) -> ManifestRow {
        ManifestRow {
            support: SupportRow {
                row_id: row_id.to_owned(),
                status: SupportStatus::Candidate,
                os: OsFamily::Windows,
                min_os_build: None,
                architecture: Architecture::X86_64,
                required_cpu_features: [CpuFeature::Avx2].into(),
                min_total_ram_bytes: Some(16 * GIB),
                gpu: None,
            },
            model: pin("test-model", 4 * GIB),
            projector: pin("test-projector", GIB),
            runtime: RuntimePin {
                artifact: pin("test-runtime-cpu", 64 * 1024 * 1024),
                source_commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                backend: Backend::Cpu,
            },
            prompt_version: "loupe-photo-v1".to_owned(),
            run_settings: RunSettings {
                context_tokens: 4096,
                max_output_tokens: 256,
                temperature: 0.1,
                gpu_layers: None,
                threads: Some(8),
                server_args: Vec::new(),
            },
            disk_requirement_bytes: 6 * GIB,
            measurements: None,
            evidence: ReleaseEvidence {
                native_package: evidence(EvidenceStatus::NotRun),
                inference_smoke: evidence(EvidenceStatus::NotRun),
            },
        }
    }

    fn certified_row(row_id: &str) -> ManifestRow {
        let mut row = candidate_row(row_id);
        row.support.status = SupportStatus::Certified;
        row.measurements = Some(measurements());
        row.evidence = ReleaseEvidence {
            native_package: evidence(EvidenceStatus::Passed),
            inference_smoke: evidence(EvidenceStatus::Passed),
        };
        row
    }

    fn manifest_bytes(rows: Vec<ManifestRow>) -> Vec<u8> {
        let manifest = serde_json::json!({
            "schema_version": SUPPORT_MANIFEST_SCHEMA_VERSION,
            "matrix_version": 1,
            "rows": rows,
        });
        serde_json::to_vec_pretty(&manifest).unwrap()
    }

    fn edited(rows: Vec<ManifestRow>, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut value: Value = serde_json::from_slice(&manifest_bytes(rows)).unwrap();
        edit(&mut value);
        serde_json::to_vec(&value).unwrap()
    }

    fn row_problem(rows: Vec<ManifestRow>) -> RowProblem {
        match verify(&manifest_bytes(rows)) {
            Err(ManifestError::InvalidRow { problem, .. }) => problem,
            other => panic!("expected an invalid row, got {other:?}"),
        }
    }

    #[test]
    fn valid_candidate_manifest_verifies() {
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let manifest = verify(&bytes).unwrap();
        assert_eq!(manifest.schema_version(), SUPPORT_MANIFEST_SCHEMA_VERSION);
        assert_eq!(manifest.matrix_version(), 1);
        assert_eq!(manifest.rows(), &[candidate_row("test-cpu")]);
    }

    #[test]
    fn valid_certified_rows_verify_including_gpu_rows() {
        let mut cuda = certified_row("test-cuda");
        cuda.support.gpu = Some(GpuRequirement {
            vendor: GpuVendor::Nvidia,
            tested_devices: [TEST_DEVICE].into(),
            min_driver_version: Some("551.61".parse().unwrap()),
            min_compute_capability: Some("8.6".parse().unwrap()),
            min_vram_bytes: Some(16 * GIB),
        });
        cuda.runtime.backend = Backend::Cuda;
        cuda.run_settings.gpu_layers = Some(99);
        let rows = vec![certified_row("test-cpu"), cuda];
        let manifest = verify(&manifest_bytes(rows.clone())).unwrap();
        assert_eq!(manifest.rows(), rows.as_slice());
    }

    #[test]
    fn empty_row_list_is_valid() {
        let manifest = verify(&manifest_bytes(Vec::new())).unwrap();
        assert!(manifest.rows().is_empty());
    }

    #[test]
    fn any_byte_change_breaks_the_signature() {
        let key = keypair();
        let trusted = trusted(&key);
        let keys = [trusted.as_str()];
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let signature = sign(&key, &bytes);
        assert!(verify_support_manifest(&bytes, &signature, &keys).is_ok());

        let mut tampered = bytes.clone();
        let position = tampered.iter().position(|&byte| byte == b'4').unwrap();
        tampered[position] = b'8';
        assert!(matches!(
            verify_support_manifest(&tampered, &signature, &keys),
            Err(ManifestError::SignatureMismatch)
        ));

        // Semantically equal JSON is still different bytes.
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let reformatted = serde_json::to_vec(&value).unwrap();
        assert_ne!(reformatted, bytes);
        assert!(matches!(
            verify_support_manifest(&reformatted, &signature, &keys),
            Err(ManifestError::SignatureMismatch)
        ));

        // A valid signature over other bytes does not transfer.
        let other = sign(&key, &manifest_bytes(Vec::new()));
        assert!(matches!(
            verify_support_manifest(&bytes, &other, &keys),
            Err(ManifestError::SignatureMismatch)
        ));
    }

    #[test]
    fn tampered_signature_text_is_rejected() {
        let key = keypair();
        let trusted = trusted(&key);
        let keys = [trusted.as_str()];
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let signature = sign(&key, &bytes);
        let lines: Vec<&str> = signature.lines().collect();
        assert_eq!(lines.len(), 4, "{signature}");

        // The trusted comment is covered by the global signature.
        let comment = replace_line(&signature, 2, "trusted comment: mochi forged manifest");
        assert!(matches!(
            verify_support_manifest(&bytes, &comment, &keys),
            Err(ManifestError::SignatureMismatch)
        ));

        // Change one base64 character inside the Ed25519 signature bytes.
        let mut signature_line = lines[1].to_owned();
        let position = signature_line.len() - 20;
        let replacement = if &signature_line[position..=position] == "A" {
            "B"
        } else {
            "A"
        };
        signature_line.replace_range(position..=position, replacement);
        let flipped = replace_line(&signature, 1, &signature_line);
        assert!(matches!(
            verify_support_manifest(&bytes, &flipped, &keys),
            Err(ManifestError::SignatureMismatch)
        ));

        // The untrusted comment is not covered and may change freely.
        let untrusted = replace_line(&signature, 0, "untrusted comment: relabelled");
        assert!(verify_support_manifest(&bytes, &untrusted, &keys).is_ok());
    }

    #[test]
    fn wrong_key_is_rejected_and_rotation_keys_are_accepted() {
        let old = keypair();
        let new = keypair();
        let (old_key, new_key) = (trusted(&old), trusted(&new));
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let old_signature = sign(&old, &bytes);
        let new_signature = sign(&new, &bytes);

        assert!(matches!(
            verify_support_manifest(&bytes, &old_signature, &[new_key.as_str()]),
            Err(ManifestError::SignatureMismatch)
        ));
        assert!(matches!(
            verify_support_manifest(&bytes, &new_signature, &[old_key.as_str()]),
            Err(ManifestError::SignatureMismatch)
        ));

        // A rotation build trusts both keys, in either order.
        for keys in [
            [old_key.as_str(), new_key.as_str()],
            [new_key.as_str(), old_key.as_str()],
        ] {
            assert!(verify_support_manifest(&bytes, &old_signature, &keys).is_ok());
            assert!(verify_support_manifest(&bytes, &new_signature, &keys).is_ok());
        }
    }

    #[test]
    fn full_public_key_file_text_is_accepted() {
        let key = keypair();
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let key_file = format!(
            "untrusted comment: minisign public key\n{}\n",
            trusted(&key)
        );
        let verified = verify_support_manifest(&bytes, &sign(&key, &bytes), &[key_file.as_str()]);
        assert!(verified.is_ok());
    }

    #[test]
    fn malformed_signatures_are_rejected() {
        let key = keypair();
        let trusted = trusted(&key);
        let keys = [trusted.as_str()];
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let signature = sign(&key, &bytes);
        let truncated = signature.lines().take(2).collect::<Vec<_>>().join("\n");
        for malformed in [
            String::new(),
            "untrusted comment: nothing else\n".to_owned(),
            truncated,
            replace_line(&signature, 1, "not base64!"),
            // Valid base64 of the two bytes "Ed": far too short.
            replace_line(&signature, 1, "RWQ="),
            replace_line(&signature, 3, "not base64!"),
        ] {
            assert!(
                matches!(
                    verify_support_manifest(&bytes, &malformed, &keys),
                    Err(ManifestError::MalformedSignature)
                ),
                "{malformed:?}"
            );
        }
    }

    #[test]
    fn missing_or_malformed_trusted_keys_are_rejected() {
        let key = keypair();
        let trusted = trusted(&key);
        let bytes = manifest_bytes(vec![candidate_row("test-cpu")]);
        let signature = sign(&key, &bytes);
        assert!(matches!(
            verify_support_manifest(&bytes, &signature, &[]),
            Err(ManifestError::NoTrustedKeys)
        ));

        let signature_line = signature.lines().nth(1).unwrap().to_owned();
        let truncated_key = trusted[..trusted.len() - 4].to_owned();
        for malformed in [
            String::new(),
            "not a key".to_owned(),
            truncated_key,
            // A signature line is not a public key.
            signature_line,
        ] {
            let keys = [trusted.as_str(), malformed.as_str()];
            assert!(
                matches!(
                    verify_support_manifest(&bytes, &signature, &keys),
                    Err(ManifestError::InvalidTrustedKey { index: 1 })
                ),
                "{malformed:?}"
            );
        }
    }

    #[test]
    fn unknown_or_missing_schema_version_is_rejected() {
        let bytes = edited(vec![candidate_row("test-cpu")], |value| {
            value["schema_version"] = 2.into();
            value["future_field"] = true.into();
        });
        assert!(matches!(
            verify(&bytes),
            Err(ManifestError::UnsupportedSchemaVersion { found: 2 })
        ));

        let bytes = edited(vec![candidate_row("test-cpu")], |value| {
            value.as_object_mut().unwrap().remove("schema_version");
        });
        assert!(matches!(verify(&bytes), Err(ManifestError::Malformed(_))));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let bytes = edited(vec![candidate_row("test-cpu")], |value| {
            value["rows"][0]["support"]["min_total_ram_byte"] = 1.into();
        });
        assert!(matches!(verify(&bytes), Err(ManifestError::Malformed(_))));
    }

    #[test]
    fn zero_matrix_version_is_rejected() {
        let bytes = edited(vec![candidate_row("test-cpu")], |value| {
            value["matrix_version"] = 0.into();
        });
        assert!(matches!(
            verify(&bytes),
            Err(ManifestError::InvalidMatrixVersion)
        ));
    }

    #[test]
    fn duplicate_row_ids_are_rejected() {
        let rows = vec![candidate_row("test-cpu"), certified_row("test-cpu")];
        assert!(matches!(
            verify(&manifest_bytes(rows)),
            Err(ManifestError::DuplicateRowId { row_id }) if row_id == "test-cpu"
        ));
    }

    #[test]
    fn invalid_hashes_are_rejected() {
        for digest in [
            "AB".repeat(32),
            "ab".repeat(31),
            "zz".repeat(32),
            String::new(),
        ] {
            let bytes = edited(vec![candidate_row("test-cpu")], |value| {
                value["rows"][0]["model"]["sha256"] = digest.clone().into();
            });
            match verify(&bytes) {
                Err(ManifestError::Malformed(error)) => {
                    assert!(error.to_string().contains("SHA-256"), "{error}")
                }
                other => panic!("expected malformed hash {digest:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn invalid_artifact_pins_are_rejected() {
        let mut row = candidate_row("test-cpu");
        row.projector.size_bytes = 0;
        assert_eq!(
            row_problem(vec![row]),
            RowProblem::InvalidArtifactSize {
                artifact: ArtifactRole::Projector
            }
        );

        for url in [
            "http://example.invalid/x",
            "https://",
            "https:///x",
            "https://a b",
        ] {
            let mut row = candidate_row("test-cpu");
            row.runtime.artifact.source_url = url.to_owned();
            assert_eq!(
                row_problem(vec![row]),
                RowProblem::InvalidSourceUrl {
                    artifact: ArtifactRole::Runtime
                },
                "{url}"
            );
        }

        let mut row = candidate_row("test-cpu");
        row.model.artifact_id = " ".to_owned();
        assert_eq!(
            row_problem(vec![row]),
            RowProblem::EmptyArtifactId {
                artifact: ArtifactRole::Model
            }
        );

        let mut row = candidate_row("test-cpu");
        row.runtime.source_commit = "main".to_owned();
        assert_eq!(row_problem(vec![row]), RowProblem::InvalidSourceCommit);
    }

    #[test]
    fn disk_requirement_must_cover_artifacts() {
        let mut row = candidate_row("test-cpu");
        row.disk_requirement_bytes = GIB;
        assert_eq!(
            row_problem(vec![row]),
            RowProblem::DiskRequirementBelowArtifacts {
                required_bytes: GIB,
                artifact_bytes: 5 * GIB + 64 * 1024 * 1024,
            }
        );
    }

    #[test]
    fn backend_must_match_row_requirements() {
        let mut row = candidate_row("test-cpu");
        row.runtime.backend = Backend::Cuda;
        assert_eq!(
            row_problem(vec![row]),
            RowProblem::BackendMismatch {
                backend: Backend::Cuda
            }
        );
        let mut row = candidate_row("test-cpu");
        row.runtime.backend = Backend::Metal;
        assert_eq!(
            row_problem(vec![row]),
            RowProblem::BackendMismatch {
                backend: Backend::Metal
            }
        );
    }

    #[test]
    fn out_of_range_settings_and_measurements_are_rejected() {
        let mut row = candidate_row("test-cpu");
        row.run_settings.max_output_tokens = 8192;
        assert_eq!(row_problem(vec![row]), RowProblem::InvalidRunSettings);

        let mut row = candidate_row("test-cpu");
        let mut invalid = measurements();
        invalid.throughput.p95_seconds_per_image = 1.0;
        row.measurements = Some(invalid);
        assert_eq!(row_problem(vec![row]), RowProblem::InvalidMeasurements);

        let mut row = candidate_row("test-cpu");
        let mut invalid = measurements();
        invalid.quality.mean_tag_score = 2.5;
        row.measurements = Some(invalid);
        assert_eq!(row_problem(vec![row]), RowProblem::InvalidMeasurements);
    }

    #[test]
    fn evidence_results_require_a_reference() {
        let mut row = candidate_row("test-cpu");
        row.evidence.inference_smoke = EvidenceRecord {
            status: EvidenceStatus::Failed,
            reference: None,
        };
        assert_eq!(
            row_problem(vec![row]),
            RowProblem::MissingEvidenceReference {
                evidence: EvidenceKind::InferenceSmoke
            }
        );
    }

    #[test]
    fn certified_rows_require_passed_package_and_inference_evidence() {
        for status in [EvidenceStatus::NotRun, EvidenceStatus::Failed] {
            let mut row = certified_row("test-cpu");
            row.evidence.native_package = evidence(status);
            assert_eq!(
                row_problem(vec![row]),
                RowProblem::MissingCertificationEvidence {
                    evidence: EvidenceKind::NativePackage
                }
            );

            let mut row = certified_row("test-cpu");
            row.evidence.inference_smoke = evidence(status);
            assert_eq!(
                row_problem(vec![row]),
                RowProblem::MissingCertificationEvidence {
                    evidence: EvidenceKind::InferenceSmoke
                }
            );
        }
    }

    #[test]
    fn certified_rows_require_measurements_meeting_the_quality_gate() {
        let mut row = certified_row("test-cpu");
        row.measurements = None;
        assert_eq!(row_problem(vec![row]), RowProblem::MissingMeasurements);

        let failing: [fn(&mut Quality); 4] = [
            |quality| quality.image_count = 49,
            |quality| quality.mean_description_score = 1.4,
            |quality| quality.mean_tag_score = 1.4,
            |quality| quality.hallucination_rate = 0.06,
        ];
        for fail in failing {
            let mut row = certified_row("test-cpu");
            let mut below = measurements();
            fail(&mut below.quality);
            row.measurements = Some(below);
            assert_eq!(row_problem(vec![row]), RowProblem::QualityBelowGate);
        }
    }

    #[test]
    fn candidate_and_withdrawn_rows_need_no_certification_evidence() {
        let mut withdrawn = candidate_row("test-withdrawn");
        withdrawn.support.status = SupportStatus::Withdrawn;
        withdrawn.evidence.inference_smoke = evidence(EvidenceStatus::Failed);
        let mut candidate = candidate_row("test-cpu");
        candidate.evidence.native_package = evidence(EvidenceStatus::Passed);
        assert!(verify(&manifest_bytes(vec![candidate, withdrawn])).is_ok());
    }
}

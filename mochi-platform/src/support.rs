//! Pure matching of host capabilities against supported-configuration rows.
//!
//! A match never certifies the host. `CertifiedMatch` means a certified row's
//! requirements are all known and met on a tested device, making the host
//! eligible for the local activation probes. `Unverified` hosts may only be
//! probed after explicit opt-in. Unknown values never satisfy a requirement.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::capabilities::{Architecture, NvidiaProbe, OsFamily, PlatformCapabilities};
use crate::cpu::{CpuFeature, FeatureState};
use crate::nvidia::NvidiaGpu;
use crate::version::{ComputeCapability, DottedVersion, PciDeviceId};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportStatus {
    Candidate,
    Certified,
    Withdrawn,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuRequirement {
    pub vendor: GpuVendor,
    /// Devices with native test evidence for this row.
    pub tested_devices: BTreeSet<PciDeviceId>,
    pub min_driver_version: Option<DottedVersion>,
    pub min_compute_capability: Option<ComputeCapability>,
    /// Compared with total device memory; free memory varies at runtime.
    pub min_vram_bytes: Option<u64>,
}

/// Unknown fields are rejected so a misspelled requirement in a signed
/// manifest cannot silently drop a minimum.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupportRow {
    pub row_id: String,
    pub status: SupportStatus,
    pub os: OsFamily,
    pub min_os_build: Option<DottedVersion>,
    pub architecture: Architecture,
    pub required_cpu_features: BTreeSet<CpuFeature>,
    pub min_total_ram_bytes: Option<u64>,
    /// `None` for CPU-only rows.
    pub gpu: Option<GpuRequirement>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Requirement {
    OsBuild,
    CpuFeature { feature: CpuFeature },
    TotalRam,
    Gpu,
    GpuDevice,
    GpuDriver,
    GpuComputeCapability,
    GpuVram,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnverifiedReason {
    UnknownValue { requirement: Requirement },
    UntestedGpuDevice { device: PciDeviceId },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Incompatibility {
    RowWithdrawn,
    OsMismatch {
        required: OsFamily,
        actual: OsFamily,
    },
    OsBuildBelowMinimum {
        required: DottedVersion,
        actual: DottedVersion,
    },
    ArchitectureMismatch {
        required: Architecture,
        actual: Architecture,
    },
    MissingCpuFeature {
        feature: CpuFeature,
    },
    TotalRamBelowMinimum {
        required_bytes: u64,
        actual_bytes: u64,
    },
    NoGpuFromVendor {
        vendor: GpuVendor,
    },
    GpuDriverBelowMinimum {
        required: DottedVersion,
        actual: DottedVersion,
    },
    GpuComputeCapabilityBelowMinimum {
        required: ComputeCapability,
        actual: ComputeCapability,
    },
    GpuVramBelowMinimum {
        required_bytes: u64,
        actual_bytes: u64,
    },
}

/// Known incompatibilities take precedence over unknown or untested values.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchOutcome {
    CertifiedMatch,
    CandidateMatch,
    Unverified { reasons: Vec<UnverifiedReason> },
    Incompatible { reasons: Vec<Incompatibility> },
}

impl MatchOutcome {
    fn rank(&self) -> u8 {
        match self {
            Self::CertifiedMatch => 3,
            Self::CandidateMatch => 2,
            Self::Unverified { .. } => 1,
            Self::Incompatible { .. } => 0,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RowMatch {
    pub row_id: String,
    /// The `nvidia-smi` index of the GPU the outcome refers to, if any.
    pub gpu_index: Option<u32>,
    pub outcome: MatchOutcome,
}

/// Match one row. For GPU rows, each GPU of the required vendor is evaluated
/// and the best outcome is returned; ties keep the lowest index.
pub fn match_row(row: &SupportRow, capabilities: &PlatformCapabilities) -> RowMatch {
    let mut host = Findings::default();
    check_host(row, capabilities, &mut host);
    let (gpu_index, outcome) = match &row.gpu {
        None => (None, host.classify(row.status)),
        Some(requirement) => match_gpus(requirement, capabilities, &host, row.status),
    };
    RowMatch {
        row_id: row.row_id.clone(),
        gpu_index,
        outcome,
    }
}

fn check_host(row: &SupportRow, capabilities: &PlatformCapabilities, findings: &mut Findings) {
    if row.status == SupportStatus::Withdrawn {
        findings.incompatible.push(Incompatibility::RowWithdrawn);
    }
    if row.os != capabilities.os.family {
        findings.incompatible.push(Incompatibility::OsMismatch {
            required: row.os.clone(),
            actual: capabilities.os.family.clone(),
        });
    } else {
        findings.require_minimum(
            row.min_os_build.as_ref(),
            capabilities.os.build.as_ref(),
            Requirement::OsBuild,
            |required, actual| Incompatibility::OsBuildBelowMinimum { required, actual },
        );
    }
    if row.architecture != capabilities.architecture {
        findings
            .incompatible
            .push(Incompatibility::ArchitectureMismatch {
                required: row.architecture.clone(),
                actual: capabilities.architecture.clone(),
            });
    }
    for &feature in &row.required_cpu_features {
        match capabilities.cpu_features.state(feature) {
            FeatureState::Present => {}
            FeatureState::Absent => findings
                .incompatible
                .push(Incompatibility::MissingCpuFeature { feature }),
            FeatureState::Unknown => findings.unknown(Requirement::CpuFeature { feature }),
        }
    }
    findings.require_minimum(
        row.min_total_ram_bytes.as_ref(),
        capabilities.memory.total_bytes.as_ref(),
        Requirement::TotalRam,
        |required_bytes, actual_bytes| Incompatibility::TotalRamBelowMinimum {
            required_bytes,
            actual_bytes,
        },
    );
}

fn match_gpus(
    requirement: &GpuRequirement,
    capabilities: &PlatformCapabilities,
    host: &Findings,
    status: SupportStatus,
) -> (Option<u32>, MatchOutcome) {
    let gpus = match (requirement.vendor, &capabilities.nvidia) {
        (GpuVendor::Nvidia, NvidiaProbe::Detected { gpus }) => gpus,
        (GpuVendor::Nvidia, NvidiaProbe::NotProbed | NvidiaProbe::Unavailable { .. }) => {
            let mut findings = host.clone();
            findings.unknown(Requirement::Gpu);
            return (None, findings.classify(status));
        }
    };
    let mut best: Option<(Option<u32>, MatchOutcome)> = None;
    for gpu in gpus {
        let mut findings = host.clone();
        check_gpu(requirement, gpu, &mut findings);
        let outcome = findings.classify(status);
        if best
            .as_ref()
            .is_none_or(|(_, current)| outcome.rank() > current.rank())
        {
            best = Some((Some(gpu.index), outcome));
        }
    }
    best.unwrap_or_else(|| {
        let mut findings = host.clone();
        findings
            .incompatible
            .push(Incompatibility::NoGpuFromVendor {
                vendor: requirement.vendor,
            });
        (None, findings.classify(status))
    })
}

fn check_gpu(requirement: &GpuRequirement, gpu: &NvidiaGpu, findings: &mut Findings) {
    findings.require_minimum(
        requirement.min_driver_version.as_ref(),
        gpu.driver_version.as_ref(),
        Requirement::GpuDriver,
        |required, actual| Incompatibility::GpuDriverBelowMinimum { required, actual },
    );
    findings.require_minimum(
        requirement.min_compute_capability.as_ref(),
        gpu.compute_capability.as_ref(),
        Requirement::GpuComputeCapability,
        |required, actual| Incompatibility::GpuComputeCapabilityBelowMinimum { required, actual },
    );
    findings.require_minimum(
        requirement.min_vram_bytes.as_ref(),
        gpu.total_vram_bytes.as_ref(),
        Requirement::GpuVram,
        |required_bytes, actual_bytes| Incompatibility::GpuVramBelowMinimum {
            required_bytes,
            actual_bytes,
        },
    );
    match gpu.pci_id {
        None => findings.unknown(Requirement::GpuDevice),
        Some(device) if !requirement.tested_devices.contains(&device) => findings
            .unverified
            .push(UnverifiedReason::UntestedGpuDevice { device }),
        Some(_) => {}
    }
}

#[derive(Clone, Debug, Default)]
struct Findings {
    incompatible: Vec<Incompatibility>,
    unverified: Vec<UnverifiedReason>,
}

impl Findings {
    fn unknown(&mut self, requirement: Requirement) {
        self.unverified
            .push(UnverifiedReason::UnknownValue { requirement });
    }

    fn require_minimum<T: Clone + Ord>(
        &mut self,
        required: Option<&T>,
        actual: Option<&T>,
        requirement: Requirement,
        below: impl FnOnce(T, T) -> Incompatibility,
    ) {
        let Some(required) = required else {
            return;
        };
        match actual {
            None => self.unknown(requirement),
            Some(actual) if actual < required => self
                .incompatible
                .push(below(required.clone(), actual.clone())),
            Some(_) => {}
        }
    }

    fn classify(self, status: SupportStatus) -> MatchOutcome {
        if !self.incompatible.is_empty() {
            return MatchOutcome::Incompatible {
                reasons: self.incompatible,
            };
        }
        if !self.unverified.is_empty() {
            return MatchOutcome::Unverified {
                reasons: self.unverified,
            };
        }
        match status {
            SupportStatus::Certified => MatchOutcome::CertifiedMatch,
            SupportStatus::Candidate => MatchOutcome::CandidateMatch,
            SupportStatus::Withdrawn => MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::RowWithdrawn],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{MemoryInfo, OsInfo};
    use crate::cpu::CpuFeatures;
    use crate::nvidia::{NVIDIA_PCI_VENDOR_ID, NvidiaSmiError};

    const GIB: u64 = 1024 * 1024 * 1024;
    const RTX_4090: PciDeviceId = PciDeviceId {
        vendor_id: NVIDIA_PCI_VENDOR_ID,
        device_id: 0x2684,
    };
    const RTX_3060: PciDeviceId = PciDeviceId {
        vendor_id: NVIDIA_PCI_VENDOR_ID,
        device_id: 0x2504,
    };

    fn version(text: &str) -> DottedVersion {
        text.parse().unwrap()
    }

    fn gpu(index: u32, pci_id: PciDeviceId, compute: &str, vram_gib: u64) -> NvidiaGpu {
        NvidiaGpu {
            index,
            name: Some("NVIDIA test GPU".to_owned()),
            pci_id: Some(pci_id),
            driver_version: Some(version("560.94")),
            compute_capability: Some(compute.parse().unwrap()),
            total_vram_bytes: Some(vram_gib * GIB),
            free_vram_bytes: Some(vram_gib * GIB),
        }
    }

    fn windows_host() -> PlatformCapabilities {
        PlatformCapabilities {
            os: OsInfo::new(
                OsFamily::Windows,
                Some("Windows 11 Pro".to_owned()),
                Some("11 (26100)".to_owned()),
                Some("26100".to_owned()),
            ),
            architecture: Architecture::X86_64,
            logical_cpus: Some(16),
            cpu_features: CpuFeatures::new(
                [CpuFeature::Avx, CpuFeature::Avx2, CpuFeature::Avx512f],
                [CpuFeature::Avx, CpuFeature::Avx2],
            ),
            memory: MemoryInfo {
                total_bytes: Some(32 * GIB),
                available_bytes: Some(20 * GIB),
            },
            nvidia: NvidiaProbe::Detected {
                gpus: vec![gpu(0, RTX_4090, "8.9", 24)],
            },
        }
    }

    fn cpu_row(status: SupportStatus) -> SupportRow {
        SupportRow {
            row_id: "bonsai-windows-x64-cpu".to_owned(),
            status,
            os: OsFamily::Windows,
            min_os_build: Some(version("22631")),
            architecture: Architecture::X86_64,
            required_cpu_features: [CpuFeature::Avx2].into(),
            min_total_ram_bytes: Some(16 * GIB),
            gpu: None,
        }
    }

    fn cuda_row(status: SupportStatus) -> SupportRow {
        SupportRow {
            row_id: "bonsai-windows-x64-cuda".to_owned(),
            gpu: Some(GpuRequirement {
                vendor: GpuVendor::Nvidia,
                tested_devices: [RTX_4090].into(),
                min_driver_version: Some(version("551.61")),
                min_compute_capability: Some("8.6".parse().unwrap()),
                min_vram_bytes: Some(16 * GIB),
            }),
            ..cpu_row(status)
        }
    }

    fn outcome(row: &SupportRow, host: &PlatformCapabilities) -> MatchOutcome {
        match_row(row, host).outcome
    }

    fn unknown(requirement: Requirement) -> UnverifiedReason {
        UnverifiedReason::UnknownValue { requirement }
    }

    #[test]
    fn certified_and_candidate_rows_match_when_everything_is_known() {
        let host = windows_host();
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Certified), &host),
            MatchOutcome::CertifiedMatch
        );
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Candidate), &host),
            MatchOutcome::CandidateMatch
        );
        let cuda = match_row(&cuda_row(SupportStatus::Certified), &host);
        assert_eq!(cuda.outcome, MatchOutcome::CertifiedMatch);
        assert_eq!(cuda.gpu_index, Some(0));
        assert_eq!(cuda.row_id, "bonsai-windows-x64-cuda");
    }

    #[test]
    fn withdrawn_rows_never_match() {
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Withdrawn), &windows_host()),
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::RowWithdrawn]
            }
        );
    }

    #[test]
    fn unknown_host_values_never_pass_minimums() {
        let mut host = windows_host();
        host.memory.total_bytes = None;
        host.os.build = None;
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Certified), &host),
            MatchOutcome::Unverified {
                reasons: vec![
                    unknown(Requirement::OsBuild),
                    unknown(Requirement::TotalRam)
                ]
            }
        );
    }

    #[test]
    fn unprobed_cpu_feature_is_unverified_and_absent_feature_is_incompatible() {
        let mut row = cpu_row(SupportStatus::Certified);
        row.required_cpu_features = [CpuFeature::Fma].into();
        assert_eq!(
            outcome(&row, &windows_host()),
            MatchOutcome::Unverified {
                reasons: vec![unknown(Requirement::CpuFeature {
                    feature: CpuFeature::Fma
                })]
            }
        );
        row.required_cpu_features = [CpuFeature::Avx512f].into();
        assert_eq!(
            outcome(&row, &windows_host()),
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::MissingCpuFeature {
                    feature: CpuFeature::Avx512f
                }]
            }
        );
    }

    #[test]
    fn known_shortfalls_are_incompatible_and_outrank_unknowns() {
        let mut host = windows_host();
        host.memory.total_bytes = Some(8 * GIB);
        host.os.build = None;
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Certified), &host),
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::TotalRamBelowMinimum {
                    required_bytes: 16 * GIB,
                    actual_bytes: 8 * GIB,
                }]
            }
        );
    }

    #[test]
    fn os_and_architecture_mismatches_are_incompatible() {
        let mut host = windows_host();
        host.os = OsInfo::new(OsFamily::Linux, None, None, Some("6.8.0".to_owned()));
        host.architecture = Architecture::Aarch64;
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Certified), &host),
            MatchOutcome::Incompatible {
                reasons: vec![
                    Incompatibility::OsMismatch {
                        required: OsFamily::Windows,
                        actual: OsFamily::Linux,
                    },
                    Incompatibility::ArchitectureMismatch {
                        required: Architecture::X86_64,
                        actual: Architecture::Aarch64,
                    },
                ]
            }
        );
    }

    #[test]
    fn os_build_below_minimum_is_incompatible() {
        let mut host = windows_host();
        host.os.build = Some(version("19045"));
        assert_eq!(
            outcome(&cpu_row(SupportStatus::Certified), &host),
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::OsBuildBelowMinimum {
                    required: version("22631"),
                    actual: version("19045"),
                }]
            }
        );
    }

    #[test]
    fn unavailable_gpu_probe_is_unverified_not_absent() {
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Unavailable {
            error: NvidiaSmiError::NotFound,
        };
        let result = match_row(&cuda_row(SupportStatus::Certified), &host);
        assert_eq!(result.gpu_index, None);
        assert_eq!(
            result.outcome,
            MatchOutcome::Unverified {
                reasons: vec![unknown(Requirement::Gpu)]
            }
        );
        host.nvidia = NvidiaProbe::NotProbed;
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Unverified {
                reasons: vec![unknown(Requirement::Gpu)]
            }
        );
    }

    #[test]
    fn successful_probe_without_gpus_is_incompatible() {
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Detected { gpus: Vec::new() };
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::NoGpuFromVendor {
                    vendor: GpuVendor::Nvidia
                }]
            }
        );
    }

    #[test]
    fn capable_but_untested_device_is_unverified() {
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Detected {
            gpus: vec![gpu(0, RTX_3060, "8.6", 16)],
        };
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Unverified {
                reasons: vec![UnverifiedReason::UntestedGpuDevice { device: RTX_3060 }]
            }
        );
    }

    #[test]
    fn untested_device_below_minimum_is_incompatible() {
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Detected {
            gpus: vec![gpu(0, RTX_3060, "7.5", 8)],
        };
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Incompatible {
                reasons: vec![
                    Incompatibility::GpuComputeCapabilityBelowMinimum {
                        required: "8.6".parse().unwrap(),
                        actual: "7.5".parse().unwrap(),
                    },
                    Incompatibility::GpuVramBelowMinimum {
                        required_bytes: 16 * GIB,
                        actual_bytes: 8 * GIB,
                    },
                ]
            }
        );
    }

    #[test]
    fn unknown_gpu_values_are_unverified_even_on_tested_devices() {
        let mut device = gpu(0, RTX_4090, "8.9", 24);
        device.driver_version = None;
        device.compute_capability = None;
        device.total_vram_bytes = None;
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Detected {
            gpus: vec![device.clone()],
        };
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Unverified {
                reasons: vec![
                    unknown(Requirement::GpuDriver),
                    unknown(Requirement::GpuComputeCapability),
                    unknown(Requirement::GpuVram),
                ]
            }
        );

        device = gpu(0, RTX_4090, "8.9", 24);
        device.pci_id = None;
        host.nvidia = NvidiaProbe::Detected { gpus: vec![device] };
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Unverified {
                reasons: vec![unknown(Requirement::GpuDevice)]
            }
        );
    }

    #[test]
    fn old_driver_is_incompatible() {
        let mut device = gpu(0, RTX_4090, "8.9", 24);
        device.driver_version = Some(version("537.58"));
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Detected { gpus: vec![device] };
        assert_eq!(
            outcome(&cuda_row(SupportStatus::Certified), &host),
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::GpuDriverBelowMinimum {
                    required: version("551.61"),
                    actual: version("537.58"),
                }]
            }
        );
    }

    #[test]
    fn best_gpu_is_selected_across_multiple_devices() {
        let mut host = windows_host();
        host.nvidia = NvidiaProbe::Detected {
            gpus: vec![
                gpu(0, RTX_3060, "7.5", 8),
                gpu(1, RTX_3060, "8.6", 16),
                gpu(2, RTX_4090, "8.9", 24),
            ],
        };
        let result = match_row(&cuda_row(SupportStatus::Candidate), &host);
        assert_eq!(result.gpu_index, Some(2));
        assert_eq!(result.outcome, MatchOutcome::CandidateMatch);
    }

    #[test]
    fn host_incompatibility_applies_to_every_gpu() {
        let mut host = windows_host();
        host.memory.total_bytes = Some(8 * GIB);
        let result = match_row(&cuda_row(SupportStatus::Certified), &host);
        assert_eq!(result.gpu_index, Some(0));
        assert_eq!(
            result.outcome,
            MatchOutcome::Incompatible {
                reasons: vec![Incompatibility::TotalRamBelowMinimum {
                    required_bytes: 16 * GIB,
                    actual_bytes: 8 * GIB,
                }]
            }
        );
    }
}

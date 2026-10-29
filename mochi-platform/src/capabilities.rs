use std::thread;

use serde::{Deserialize, Serialize};
use sysinfo::System;

use crate::cpu::{CpuFeatures, detect_cpu_features};
use crate::nvidia::{NvidiaGpu, NvidiaSmiError, NvidiaSmiOptions, query_nvidia_smi};
use crate::version::DottedVersion;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsFamily {
    Windows,
    Macos,
    Linux,
    Other(String),
}

impl OsFamily {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "macos" => Self::Macos,
            "linux" => Self::Linux,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// Architecture of the running build. An emulated x64 build on ARM reports
/// `X86_64`, which is the architecture its runtime artifacts must match.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    X86_64,
    Aarch64,
    Other(String),
}

impl Architecture {
    pub fn current() -> Self {
        match std::env::consts::ARCH {
            "x86_64" => Self::X86_64,
            "aarch64" => Self::Aarch64,
            other => Self::Other(other.to_owned()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OsInfo {
    pub family: OsFamily,
    pub name: Option<String>,
    pub version: Option<String>,
    pub kernel_version: Option<String>,
    /// Comparable build: the kernel-reported build on Windows, the OS version
    /// on macOS, and the kernel version on Linux. Unknown when unparseable.
    pub build: Option<DottedVersion>,
}

impl OsInfo {
    pub fn new(
        family: OsFamily,
        name: Option<String>,
        version: Option<String>,
        kernel_version: Option<String>,
    ) -> Self {
        let build_source = match family {
            OsFamily::Windows | OsFamily::Linux => kernel_version.as_deref(),
            OsFamily::Macos => version.as_deref(),
            OsFamily::Other(_) => None,
        };
        let build = build_source.and_then(DottedVersion::parse_leading);
        Self {
            family,
            name,
            version,
            kernel_version,
            build,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MemoryInfo {
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NvidiaProbe {
    NotProbed,
    /// `nvidia-smi` could not report; GPU presence is unknown, not absent.
    Unavailable {
        error: NvidiaSmiError,
    },
    Detected {
        gpus: Vec<NvidiaGpu>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    pub os: OsInfo,
    pub architecture: Architecture,
    pub logical_cpus: Option<u32>,
    pub cpu_features: CpuFeatures,
    pub memory: MemoryInfo,
    pub nvidia: NvidiaProbe,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetectOptions {
    /// `None` skips the NVIDIA probe.
    pub nvidia_smi: Option<NvidiaSmiOptions>,
}

impl Default for DetectOptions {
    fn default() -> Self {
        Self {
            nvidia_smi: Some(NvidiaSmiOptions::default()),
        }
    }
}

/// Report host capabilities. Blocks for up to twice the `nvidia-smi` timeout.
pub fn detect(options: &DetectOptions) -> PlatformCapabilities {
    let mut system = System::new();
    system.refresh_memory();
    PlatformCapabilities {
        os: OsInfo::new(
            OsFamily::current(),
            System::long_os_version(),
            System::os_version(),
            System::kernel_version(),
        ),
        architecture: Architecture::current(),
        logical_cpus: thread::available_parallelism()
            .ok()
            .and_then(|count| u32::try_from(count.get()).ok()),
        cpu_features: detect_cpu_features(),
        memory: MemoryInfo {
            total_bytes: known_bytes(system.total_memory()),
            available_bytes: known_bytes(system.available_memory()),
        },
        nvidia: match &options.nvidia_smi {
            None => NvidiaProbe::NotProbed,
            Some(nvidia_smi) => match query_nvidia_smi(nvidia_smi) {
                Ok(gpus) => NvidiaProbe::Detected { gpus },
                Err(error) => NvidiaProbe::Unavailable { error },
            },
        },
    }
}

/// sysinfo reports zero when a value cannot be read.
fn known_bytes(bytes: u64) -> Option<u64> {
    (bytes > 0).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_build_uses_the_platform_specific_source() {
        let windows = OsInfo::new(
            OsFamily::Windows,
            None,
            Some("11 (26100)".to_owned()),
            Some("26100".to_owned()),
        );
        assert_eq!(windows.build, Some(DottedVersion::new([26100])));

        let macos = OsInfo::new(
            OsFamily::Macos,
            None,
            Some("14.5".to_owned()),
            Some("23.5.0".to_owned()),
        );
        assert_eq!(macos.build, Some(DottedVersion::new([14, 5])));

        let linux = OsInfo::new(
            OsFamily::Linux,
            None,
            Some("24.04".to_owned()),
            Some("6.6.87.2-microsoft-standard-WSL2".to_owned()),
        );
        assert_eq!(linux.build, Some(DottedVersion::new([6, 6, 87, 2])));

        let unknown = OsInfo::new(OsFamily::Linux, None, None, Some("custom".to_owned()));
        assert_eq!(unknown.build, None);
    }

    #[test]
    fn zero_memory_readings_are_unknown() {
        assert_eq!(known_bytes(0), None);
        assert_eq!(known_bytes(1024), Some(1024));
    }

    #[test]
    fn detection_without_nvidia_probe_reports_host_basics() {
        let capabilities = detect(&DetectOptions { nvidia_smi: None });
        assert_eq!(capabilities.os.family, OsFamily::current());
        assert_eq!(capabilities.architecture, Architecture::current());
        assert_eq!(capabilities.nvidia, NvidiaProbe::NotProbed);
    }
}

/// Free bytes on the volume that holds `path`, the longest matching mount
/// point. `None` when no mounted volume contains it.
pub fn available_space(path: &std::path::Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|disk| path.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map(sysinfo::Disk::available_space)
}

#[cfg(test)]
mod space_tests {
    #[test]
    fn the_temporary_directory_reports_free_space() {
        let directory = tempfile::tempdir().unwrap();
        assert!(super::available_space(directory.path()).is_some_and(|free| free > 0));
    }
}

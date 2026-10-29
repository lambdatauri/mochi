use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::version::{ComputeCapability, DottedVersion, PciDeviceId};

pub const NVIDIA_PCI_VENDOR_ID: u16 = 0x10de;

const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NvidiaSmiOptions {
    /// Program invoked directly, never through a shell.
    pub program: PathBuf,
    /// Deadline for each `nvidia-smi` invocation.
    pub timeout: Duration,
}

impl Default for NvidiaSmiOptions {
    fn default() -> Self {
        Self {
            program: PathBuf::from("nvidia-smi"),
            timeout: Duration::from_secs(5),
        }
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NvidiaSmiError {
    #[error("nvidia-smi was not found")]
    NotFound,
    #[error("nvidia-smi could not be started: {io_error}")]
    Spawn { io_error: String },
    #[error("waiting for nvidia-smi failed: {io_error}")]
    Wait { io_error: String },
    #[error("reading nvidia-smi output failed: {io_error}")]
    Read { io_error: String },
    #[error("nvidia-smi did not finish within {timeout_ms} ms")]
    TimedOut { timeout_ms: u64 },
    #[error("nvidia-smi exited unsuccessfully with code {exit_code:?}")]
    Failed { exit_code: Option<i32> },
    #[error("nvidia-smi output exceeded {limit_bytes} bytes")]
    OutputTooLarge { limit_bytes: u64 },
    #[error("nvidia-smi output was not valid UTF-8")]
    InvalidUtf8,
    #[error("nvidia-smi output line {line}: {message}")]
    Parse { line: usize, message: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NvidiaGpu {
    pub index: u32,
    pub name: Option<String>,
    pub pci_id: Option<PciDeviceId>,
    pub driver_version: Option<DottedVersion>,
    pub compute_capability: Option<ComputeCapability>,
    pub total_vram_bytes: Option<u64>,
    pub free_vram_bytes: Option<u64>,
}

/// Field layout of a `--query-gpu` request. The name is last so a comma in a
/// product name cannot shift the other columns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryShape {
    WithComputeCapability,
    /// Older drivers reject the `compute_cap` field.
    WithoutComputeCapability,
}

impl QueryShape {
    fn fields(self) -> &'static str {
        match self {
            Self::WithComputeCapability => {
                "index,pci.device_id,driver_version,memory.total,memory.free,compute_cap,name"
            }
            Self::WithoutComputeCapability => {
                "index,pci.device_id,driver_version,memory.total,memory.free,name"
            }
        }
    }

    fn field_count(self) -> usize {
        match self {
            Self::WithComputeCapability => 7,
            Self::WithoutComputeCapability => 6,
        }
    }
}

/// Query NVIDIA GPUs, retrying without `compute_cap` if the driver rejects it.
pub fn query_nvidia_smi(options: &NvidiaSmiOptions) -> Result<Vec<NvidiaGpu>, NvidiaSmiError> {
    match run_query(options, QueryShape::WithComputeCapability) {
        Err(NvidiaSmiError::Failed { .. }) => {
            run_query(options, QueryShape::WithoutComputeCapability)
        }
        result => result,
    }
}

fn run_query(
    options: &NvidiaSmiOptions,
    shape: QueryShape,
) -> Result<Vec<NvidiaGpu>, NvidiaSmiError> {
    let query = format!("--query-gpu={}", shape.fields());
    let output = run_with_timeout(
        &options.program,
        &[query.as_str(), "--format=csv,noheader,nounits"],
        options.timeout,
    )?;
    let text = String::from_utf8(output).map_err(|_| NvidiaSmiError::InvalidUtf8)?;
    parse_nvidia_smi_csv(&text, shape)
}

/// Parse `--format=csv,noheader,nounits` output. Values reported as `[N/A]`,
/// `[Not Supported]`, or similar stay unknown; malformed values are errors.
pub fn parse_nvidia_smi_csv(
    text: &str,
    shape: QueryShape,
) -> Result<Vec<NvidiaGpu>, NvidiaSmiError> {
    let mut gpus = Vec::new();
    for (offset, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let line_number = offset + 1;
        let error = |message: &str| NvidiaSmiError::Parse {
            line: line_number,
            message: message.to_owned(),
        };
        let fields: Vec<&str> = line
            .splitn(shape.field_count(), ',')
            .map(str::trim)
            .collect();
        if fields.len() != shape.field_count() {
            return Err(error("unexpected field count"));
        }
        let index = fields[0]
            .parse::<u32>()
            .map_err(|_| error("invalid GPU index"))?;
        let pci_id = known(fields[1])
            .map(parse_pci_device_id)
            .transpose()
            .map_err(|()| error("invalid PCI device ID"))?;
        let driver_version = known(fields[2])
            .map(str::parse::<DottedVersion>)
            .transpose()
            .map_err(|_| error("invalid driver version"))?;
        let total_vram_bytes = known(fields[3])
            .map(parse_mib)
            .transpose()
            .map_err(|()| error("invalid total memory"))?;
        let free_vram_bytes = known(fields[4])
            .map(parse_mib)
            .transpose()
            .map_err(|()| error("invalid free memory"))?;
        let (compute_capability, name) = match shape {
            QueryShape::WithComputeCapability => (
                known(fields[5])
                    .map(str::parse::<ComputeCapability>)
                    .transpose()
                    .map_err(|_| error("invalid compute capability"))?,
                fields[6],
            ),
            QueryShape::WithoutComputeCapability => (None, fields[5]),
        };
        gpus.push(NvidiaGpu {
            index,
            name: known(name).map(str::to_owned),
            pci_id,
            driver_version,
            compute_capability,
            total_vram_bytes,
            free_vram_bytes,
        });
    }
    Ok(gpus)
}

fn known(value: &str) -> Option<&str> {
    let unknown = value.is_empty() || value.starts_with('[') || value.eq_ignore_ascii_case("n/a");
    (!unknown).then_some(value)
}

/// `pci.device_id` packs the device ID in the high 16 bits and the vendor ID
/// in the low 16 bits, e.g. `0x268410DE`.
fn parse_pci_device_id(value: &str) -> Result<PciDeviceId, ()> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .ok_or(())?;
    if hex.is_empty() || hex.len() > 8 {
        return Err(());
    }
    let packed = u32::from_str_radix(hex, 16).map_err(|_| ())?;
    Ok(PciDeviceId {
        vendor_id: (packed & 0xffff) as u16,
        device_id: (packed >> 16) as u16,
    })
}

fn parse_mib(value: &str) -> Result<u64, ()> {
    value
        .parse::<u64>()
        .map_err(|_| ())?
        .checked_mul(MIB)
        .ok_or(())
}

fn run_with_timeout(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, NvidiaSmiError> {
    let mut child = crate::process::background_command(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => NvidiaSmiError::NotFound,
            kind => NvidiaSmiError::Spawn {
                io_error: kind.to_string(),
            },
        })?;
    let Some(stdout) = child.stdout.take() else {
        terminate(&mut child);
        return Err(NvidiaSmiError::Spawn {
            io_error: "stdout pipe unavailable".to_owned(),
        });
    };
    // Drain stdout concurrently so a full pipe cannot stall the child.
    let reader = thread::spawn(move || {
        let mut buffer = Vec::new();
        stdout
            .take(MAX_OUTPUT_BYTES + 1)
            .read_to_end(&mut buffer)
            .map(|_| buffer)
    });

    let deadline = Instant::now().checked_add(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if deadline.is_some_and(|deadline| Instant::now() >= deadline) => {
                terminate(&mut child);
                return Err(NvidiaSmiError::TimedOut {
                    timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                });
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(error) => {
                terminate(&mut child);
                return Err(NvidiaSmiError::Wait {
                    io_error: error.kind().to_string(),
                });
            }
        }
    };

    let output = reader
        .join()
        .map_err(|_| NvidiaSmiError::Read {
            io_error: "reader thread panicked".to_owned(),
        })?
        .map_err(|error| NvidiaSmiError::Read {
            io_error: error.kind().to_string(),
        })?;
    if !status.success() {
        return Err(NvidiaSmiError::Failed {
            exit_code: status.code(),
        });
    }
    if output.len() as u64 > MAX_OUTPUT_BYTES {
        return Err(NvidiaSmiError::OutputTooLarge {
            limit_bytes: MAX_OUTPUT_BYTES,
        });
    }
    Ok(output)
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;

    #[test]
    fn parses_full_query_rows() {
        let output = "0, 0x268410DE, 560.94, 24564, 23020, 8.9, NVIDIA GeForce RTX 4090\r\n\
                      1, 0x1E8710DE, 560.94, 8192, 8000, 7.5, NVIDIA GeForce RTX 2080\r\n";
        let gpus = parse_nvidia_smi_csv(output, QueryShape::WithComputeCapability).unwrap();
        assert_eq!(gpus.len(), 2);
        assert_eq!(
            gpus[0],
            NvidiaGpu {
                index: 0,
                name: Some("NVIDIA GeForce RTX 4090".to_owned()),
                pci_id: Some(PciDeviceId {
                    vendor_id: NVIDIA_PCI_VENDOR_ID,
                    device_id: 0x2684,
                }),
                driver_version: Some("560.94".parse().unwrap()),
                compute_capability: Some(ComputeCapability { major: 8, minor: 9 }),
                total_vram_bytes: Some(24564 * MIB),
                free_vram_bytes: Some(23020 * MIB),
            }
        );
        assert_eq!(gpus[1].index, 1);
        assert_eq!(gpus[1].total_vram_bytes, Some(8 * GIB));
    }

    #[test]
    fn unavailable_values_stay_unknown() {
        let output = "0, [N/A], [N/A], [Not Supported], [Unknown Error], [N/A], [N/A]\n";
        let gpus = parse_nvidia_smi_csv(output, QueryShape::WithComputeCapability).unwrap();
        let gpu = &gpus[0];
        assert_eq!(gpu.name, None);
        assert_eq!(gpu.pci_id, None);
        assert_eq!(gpu.driver_version, None);
        assert_eq!(gpu.compute_capability, None);
        assert_eq!(gpu.total_vram_bytes, None);
        assert_eq!(gpu.free_vram_bytes, None);
    }

    #[test]
    fn legacy_shape_has_no_compute_capability() {
        let output = "0, 0x1B8010DE, 470.82, 8192, 7900, NVIDIA GeForce GTX 1080\n";
        let gpus = parse_nvidia_smi_csv(output, QueryShape::WithoutComputeCapability).unwrap();
        assert_eq!(gpus[0].compute_capability, None);
        assert_eq!(gpus[0].name.as_deref(), Some("NVIDIA GeForce GTX 1080"));
    }

    #[test]
    fn names_may_contain_commas_and_blank_lines_are_ignored() {
        let output = "\n0, 0x20B010DE, 550.54.15, 40960, 40000, 8.0, NVIDIA A100, PCIe\n\n";
        let gpus = parse_nvidia_smi_csv(output, QueryShape::WithComputeCapability).unwrap();
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name.as_deref(), Some("NVIDIA A100, PCIe"));
        assert_eq!(
            gpus[0].driver_version,
            Some(DottedVersion::new([550, 54, 15]))
        );
    }

    #[test]
    fn empty_output_yields_no_gpus() {
        assert_eq!(
            parse_nvidia_smi_csv("", QueryShape::WithComputeCapability).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn malformed_rows_are_rejected_with_line_numbers() {
        let cases = [
            ("0, 0x268410DE, 560.94\n", "unexpected field count"),
            (
                "x, 0x268410DE, 560.94, 1, 1, 8.9, GPU\n",
                "invalid GPU index",
            ),
            (
                "0, 268410DE, 560.94, 1, 1, 8.9, GPU\n",
                "invalid PCI device ID",
            ),
            (
                "0, 0x268410DE, beta, 1, 1, 8.9, GPU\n",
                "invalid driver version",
            ),
            (
                "0, 0x268410DE, 560.94, lots, 1, 8.9, GPU\n",
                "invalid total memory",
            ),
            (
                "0, 0x268410DE, 560.94, 1, 1, 8, GPU\n",
                "invalid compute capability",
            ),
            (
                "0, 0x268410DE, 560.94, 18446744073709551615, 1, 8.9, GPU\n",
                "invalid total memory",
            ),
        ];
        for (output, message) in cases {
            let error =
                parse_nvidia_smi_csv(output, QueryShape::WithComputeCapability).expect_err(output);
            assert_eq!(
                error,
                NvidiaSmiError::Parse {
                    line: 1,
                    message: message.to_owned()
                },
                "{output}"
            );
        }
        let error = parse_nvidia_smi_csv(
            "0, 0x268410DE, 560.94, 1, 1, 8.9, GPU\nbad\n",
            QueryShape::WithComputeCapability,
        )
        .unwrap_err();
        assert!(matches!(error, NvidiaSmiError::Parse { line: 2, .. }));
    }

    #[test]
    fn missing_program_reports_not_found() {
        let options = NvidiaSmiOptions {
            program: PathBuf::from("mochi-test-nonexistent-nvidia-smi"),
            timeout: Duration::from_secs(1),
        };
        assert_eq!(query_nvidia_smi(&options), Err(NvidiaSmiError::NotFound));
    }
}

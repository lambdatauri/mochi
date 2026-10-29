use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("invalid version string")]
pub struct InvalidVersion;

/// Numeric dotted version such as a driver version or OS build.
///
/// Trailing zero components are dropped so `560.0` equals `560` and the
/// derived lexicographic ordering matches zero-padded comparison.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DottedVersion(Vec<u32>);

impl DottedVersion {
    pub fn new(components: impl IntoIterator<Item = u32>) -> Self {
        let mut components: Vec<u32> = components.into_iter().collect();
        while components.last() == Some(&0) {
            components.pop();
        }
        Self(components)
    }

    /// Parse the leading dotted number of an OS-reported string, e.g.
    /// `6.6.87.2-microsoft-standard-WSL2` or `11 (26100)`.
    pub fn parse_leading(text: &str) -> Option<Self> {
        let text = text.trim_start();
        let end = text
            .find(|character: char| !(character.is_ascii_digit() || character == '.'))
            .unwrap_or(text.len());
        Self::from_components(text[..end].trim_end_matches('.'))
    }

    pub fn components(&self) -> &[u32] {
        &self.0
    }

    fn from_components(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        text.split('.')
            .map(|component| {
                if component.is_empty() || !component.bytes().all(|byte| byte.is_ascii_digit()) {
                    None
                } else {
                    component.parse::<u32>().ok()
                }
            })
            .collect::<Option<Vec<_>>>()
            .map(Self::new)
    }
}

impl FromStr for DottedVersion {
    type Err = InvalidVersion;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_components(text.trim()).ok_or(InvalidVersion)
    }
}

impl TryFrom<String> for DottedVersion {
    type Error = InvalidVersion;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<DottedVersion> for String {
    fn from(version: DottedVersion) -> Self {
        version.to_string()
    }
}

impl fmt::Display for DottedVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((first, rest)) = self.0.split_first() else {
            return formatter.write_str("0");
        };
        write!(formatter, "{first}")?;
        for component in rest {
            write!(formatter, ".{component}")?;
        }
        Ok(())
    }
}

/// CUDA compute capability, e.g. `8.9`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ComputeCapability {
    pub major: u32,
    pub minor: u32,
}

impl FromStr for ComputeCapability {
    type Err = InvalidVersion;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (major, minor) = text.trim().split_once('.').ok_or(InvalidVersion)?;
        let parse = |part: &str| {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(InvalidVersion);
            }
            part.parse::<u32>().map_err(|_| InvalidVersion)
        };
        Ok(Self {
            major: parse(major)?,
            minor: parse(minor)?,
        })
    }
}

impl TryFrom<String> for ComputeCapability {
    type Error = InvalidVersion;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<ComputeCapability> for String {
    fn from(capability: ComputeCapability) -> Self {
        capability.to_string()
    }
}

impl fmt::Display for ComputeCapability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.major, self.minor)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct PciDeviceId {
    pub vendor_id: u16,
    pub device_id: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotted_versions_compare_numerically_with_zero_padding() {
        let v = |text: &str| text.parse::<DottedVersion>().unwrap();
        assert!(v("560.94") > v("551.86"));
        assert!(v("550.54.15") > v("550.54.4"));
        assert!(v("10") < v("10.0.1"));
        assert_eq!(v("560.0"), v("560"));
        assert_eq!(v("560.0").to_string(), "560");
    }

    #[test]
    fn strict_parse_rejects_non_numeric_text() {
        for text in ["", ".", "1..2", "1.2.", "v1", "1.2-beta", "99999999999"] {
            assert_eq!(text.parse::<DottedVersion>(), Err(InvalidVersion), "{text}");
        }
    }

    #[test]
    fn leading_parse_extracts_os_reported_versions() {
        assert_eq!(
            DottedVersion::parse_leading("6.6.87.2-microsoft-standard-WSL2"),
            Some(DottedVersion::new([6, 6, 87, 2]))
        );
        assert_eq!(
            DottedVersion::parse_leading("11 (26100)"),
            Some(DottedVersion::new([11]))
        );
        assert_eq!(
            DottedVersion::parse_leading("14.5."),
            Some(DottedVersion::new([14, 5]))
        );
        assert_eq!(DottedVersion::parse_leading("Darwin"), None);
    }

    #[test]
    fn compute_capability_parses_and_orders() {
        let c = |text: &str| text.parse::<ComputeCapability>().unwrap();
        assert_eq!(c("8.9"), ComputeCapability { major: 8, minor: 9 });
        assert!(c("8.9") > c("8.6"));
        assert!(c("12.0") > c("9.0"));
        for text in ["8", "8.", ".9", "8.9.1", "a.b", "[N/A]"] {
            assert!(text.parse::<ComputeCapability>().is_err(), "{text}");
        }
    }
}

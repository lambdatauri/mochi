use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// CPU features relevant to `llama.cpp` runtime builds.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuFeature {
    Sse42,
    Avx,
    Avx2,
    Fma,
    F16c,
    Avx512f,
    Avx512bw,
    Avx512vl,
    Avx512vnni,
    Neon,
    Dotprod,
    Fp16,
    I8mm,
    Sve,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeatureState {
    Present,
    Absent,
    /// Not probed on this host, e.g. an x86 feature on an ARM build.
    Unknown,
}

/// Feature flags with explicit knowledge of which features were probed, so an
/// unprobed feature reads as unknown rather than absent.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CpuFeatures {
    probed: BTreeSet<CpuFeature>,
    present: BTreeSet<CpuFeature>,
}

impl CpuFeatures {
    pub fn new(
        probed: impl IntoIterator<Item = CpuFeature>,
        present: impl IntoIterator<Item = CpuFeature>,
    ) -> Self {
        let mut features = Self {
            probed: probed.into_iter().collect(),
            present: BTreeSet::new(),
        };
        for feature in present {
            features.record(feature, true);
        }
        features
    }

    pub fn state(&self, feature: CpuFeature) -> FeatureState {
        if self.present.contains(&feature) {
            FeatureState::Present
        } else if self.probed.contains(&feature) {
            FeatureState::Absent
        } else {
            FeatureState::Unknown
        }
    }

    pub fn present(&self) -> impl Iterator<Item = CpuFeature> + '_ {
        self.present.iter().copied()
    }

    fn record(&mut self, feature: CpuFeature, present: bool) {
        self.probed.insert(feature);
        if present {
            self.present.insert(feature);
        }
    }
}

pub(crate) fn detect_cpu_features() -> CpuFeatures {
    detect_for_target()
}

#[cfg(target_arch = "x86_64")]
fn detect_for_target() -> CpuFeatures {
    let mut features = CpuFeatures::default();
    macro_rules! probe {
        ($feature:expr, $name:tt) => {
            features.record($feature, std::arch::is_x86_feature_detected!($name));
        };
    }
    probe!(CpuFeature::Sse42, "sse4.2");
    probe!(CpuFeature::Avx, "avx");
    probe!(CpuFeature::Avx2, "avx2");
    probe!(CpuFeature::Fma, "fma");
    probe!(CpuFeature::F16c, "f16c");
    probe!(CpuFeature::Avx512f, "avx512f");
    probe!(CpuFeature::Avx512bw, "avx512bw");
    probe!(CpuFeature::Avx512vl, "avx512vl");
    probe!(CpuFeature::Avx512vnni, "avx512vnni");
    features
}

#[cfg(target_arch = "aarch64")]
fn detect_for_target() -> CpuFeatures {
    let mut features = CpuFeatures::default();
    macro_rules! probe {
        ($feature:expr, $name:tt) => {
            features.record($feature, std::arch::is_aarch64_feature_detected!($name));
        };
    }
    probe!(CpuFeature::Neon, "neon");
    probe!(CpuFeature::Dotprod, "dotprod");
    probe!(CpuFeature::Fp16, "fp16");
    probe!(CpuFeature::I8mm, "i8mm");
    probe!(CpuFeature::Sve, "sve");
    features
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn detect_for_target() -> CpuFeatures {
    CpuFeatures::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unprobed_features_are_unknown_not_absent() {
        let features = CpuFeatures::new([CpuFeature::Avx, CpuFeature::Avx2], [CpuFeature::Avx]);
        assert_eq!(features.state(CpuFeature::Avx), FeatureState::Present);
        assert_eq!(features.state(CpuFeature::Avx2), FeatureState::Absent);
        assert_eq!(features.state(CpuFeature::Neon), FeatureState::Unknown);
    }

    #[test]
    fn present_features_count_as_probed() {
        let features = CpuFeatures::new([], [CpuFeature::Fma]);
        assert_eq!(features.state(CpuFeature::Fma), FeatureState::Present);
    }

    #[test]
    fn detection_only_reports_features_for_the_build_target() {
        let features = detect_cpu_features();
        let foreign = if cfg!(target_arch = "x86_64") {
            CpuFeature::Neon
        } else {
            CpuFeature::Avx2
        };
        assert_eq!(features.state(foreign), FeatureState::Unknown);
    }
}

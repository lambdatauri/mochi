//! Read-only discovery and import of the XMP belonging to one physical location.
//!
//! Callers always pass the RAW path. When a RAW and a JPEG share a basename,
//! `IMG.xmp` belongs to the RAW, so ownership is never inferred from a JPEG.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use mochi_core::{ContentHash, EntryClass, EntryClassifier, FileNameMatcher, is_raw_candidate};

use crate::XmpError;
use crate::parse::{MAX_PACKET_BYTES, XmpDiagnostic, XmpKeywords, parse_keywords_with_salvage};

/// Naming convention a sidecar was found under.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SidecarConvention {
    /// `IMG.xmp`, written by Lightroom and Camera Raw.
    Lightroom,
    /// `IMG.EXT.xmp`, written by darktable.
    Darktable,
}

/// Where an imported packet came from. Each sidecar is separate provenance,
/// even when both conventions exist for the same RAW.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum XmpProvenance {
    Sidecar {
        convention: SidecarConvention,
        path: PathBuf,
    },
    /// XMP embedded in a DNG, as exposed by the metadata layer.
    DngEmbedded,
    /// Directory enumeration failed before an individual sidecar was known.
    Directory(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SidecarCandidate {
    convention: SidecarConvention,
    path: PathBuf,
    ambiguous_owner: bool,
}

impl SidecarCandidate {
    #[must_use]
    pub fn convention(&self) -> SidecarConvention {
        self.convention
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn has_ambiguous_owner(&self) -> bool {
        self.ambiguous_owner
    }

    #[must_use]
    pub fn provenance(&self) -> XmpProvenance {
        XmpProvenance::Sidecar {
            convention: self.convention,
            path: self.path.clone(),
        }
    }
}

/// Keywords imported from one packet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct XmpImport {
    pub provenance: XmpProvenance,
    /// BLAKE3 of the packet bytes as read, for change detection.
    pub packet_hash: ContentHash,
    pub keywords: XmpKeywords,
    /// Present when only complete keyword items could be recovered from a
    /// malformed packet. Such a packet must never be used for write-back.
    pub diagnostic: Option<XmpDiagnostic>,
}

impl XmpImport {
    /// A clean Lightroom-convention sidecar. This does not authorize writing:
    /// the separate platform no-lost-update gate is still required.
    #[must_use]
    pub fn is_clean_lightroom_sidecar(&self) -> bool {
        self.diagnostic.is_none()
            && matches!(
                &self.provenance,
                XmpProvenance::Sidecar {
                    convention: SidecarConvention::Lightroom,
                    ..
                }
            )
    }
}

#[derive(Debug)]
pub struct ImportFailure {
    pub provenance: XmpProvenance,
    pub error: XmpError,
}

/// Every XMP source found for one location. A failing source does not hide
/// keywords from the others.
#[derive(Debug, Default)]
pub struct LocationImport {
    pub imports: Vec<XmpImport>,
    pub failures: Vec<ImportFailure>,
}

/// Whether `candidate` is a sidecar of the RAW named `raw_file_name`. The
/// `.xmp` extension is matched ignoring ASCII case; basename comparison is
/// supplied by the platform adapter for this directory.
#[must_use]
pub fn sidecar_convention(
    directory: &Path,
    raw_file_name: &OsStr,
    candidate: &OsStr,
    matcher: &impl FileNameMatcher,
) -> Option<SidecarConvention> {
    let candidate = Path::new(candidate);
    if !candidate
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xmp"))
    {
        return None;
    }
    let candidate_stem = candidate.file_stem()?;
    if matcher.equivalent(directory, candidate_stem, raw_file_name) {
        return Some(SidecarConvention::Darktable);
    }
    let raw = Path::new(raw_file_name);
    (raw.extension().is_some()
        && raw
            .file_stem()
            .is_some_and(|stem| matcher.equivalent(directory, stem, candidate_stem)))
    .then_some(SidecarConvention::Lightroom)
}

/// Adjacent sidecars of a RAW or DNG file, Lightroom convention first.
/// Symbolic links and non-files are skipped. Cloud placeholders are returned
/// as candidates but refused at import, so callers receive a diagnostic.
pub fn discover_sidecars(
    raw_path: &Path,
    classifier: &impl EntryClassifier,
    matcher: &impl FileNameMatcher,
) -> Result<Vec<SidecarCandidate>, XmpError> {
    let (candidates, failures) = scan_sidecars(raw_path, classifier, matcher)?;
    if let Some(failure) = failures.into_iter().next() {
        Err(failure.error)
    } else {
        Ok(candidates)
    }
}

fn scan_sidecars(
    raw_path: &Path,
    classifier: &impl EntryClassifier,
    matcher: &impl FileNameMatcher,
) -> Result<(Vec<SidecarCandidate>, Vec<ImportFailure>), XmpError> {
    let raw_file_name = raw_path.file_name().ok_or(XmpError::NotRawPath)?;
    if !is_raw_candidate(raw_file_name) {
        return Err(XmpError::NotRawPath);
    }
    let directory = raw_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));

    let mut candidates = Vec::new();
    let mut failures = Vec::new();
    let mut same_stem_raws = 0usize;
    let mut ownership_uncertain = false;
    let raw_stem = Path::new(raw_file_name).file_stem();
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            failures.push(ImportFailure {
                provenance: XmpProvenance::Directory(directory.to_owned()),
                error: XmpError::Io(error),
            });
            return Ok((candidates, failures));
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                ownership_uncertain = true;
                failures.push(ImportFailure {
                    provenance: XmpProvenance::Directory(directory.to_owned()),
                    error: XmpError::Io(error),
                });
                continue;
            }
        };
        let file_name = entry.file_name();
        if is_raw_candidate(&file_name)
            && Path::new(&file_name)
                .file_stem()
                .zip(raw_stem)
                .is_some_and(|(left, right)| matcher.equivalent(directory, left, right))
        {
            match entry.file_type() {
                Ok(kind) if kind.is_file() => same_stem_raws += 1,
                Ok(_) => {}
                Err(error) => {
                    ownership_uncertain = true;
                    failures.push(ImportFailure {
                        provenance: XmpProvenance::Directory(directory.to_owned()),
                        error: XmpError::Io(error),
                    });
                }
            }
        }
        let Some(convention) = sidecar_convention(directory, raw_file_name, &file_name, matcher)
        else {
            continue;
        };
        // Classification uses no-follow metadata, so a cloud placeholder is
        // not opened or hydrated merely to discover it.
        let metadata = match fs::symlink_metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(error) => {
                failures.push(ImportFailure {
                    provenance: XmpProvenance::Sidecar {
                        convention,
                        path: entry.path(),
                    },
                    error: XmpError::Io(error),
                });
                continue;
            }
        };
        if matches!(
            classifier.classify(&metadata),
            EntryClass::File | EntryClass::CloudPlaceholder
        ) {
            candidates.push(SidecarCandidate {
                convention,
                path: entry.path(),
                ambiguous_owner: false,
            });
        }
    }
    candidates.sort_by(|left, right| {
        left.convention
            .cmp(&right.convention)
            .then_with(|| left.path.cmp(&right.path))
    });
    let multiple_lightroom_sidecars = candidates
        .iter()
        .filter(|candidate| candidate.convention == SidecarConvention::Lightroom)
        .count()
        > 1;
    if same_stem_raws > 1 || ownership_uncertain || multiple_lightroom_sidecars {
        for candidate in &mut candidates {
            if candidate.convention == SidecarConvention::Lightroom {
                candidate.ambiguous_owner = true;
            }
        }
    }
    Ok((candidates, failures))
}

/// Read one sidecar read-only and import its keywords.
pub fn import_sidecar(
    candidate: &SidecarCandidate,
    classifier: &impl EntryClassifier,
) -> Result<XmpImport, XmpError> {
    if candidate.ambiguous_owner {
        return Err(XmpError::AmbiguousOwner);
    }
    let packet = read_sidecar(&candidate.path, classifier)?;
    import_packet(candidate.provenance(), &packet)
}

/// Import XMP bytes the metadata layer extracted from a DNG. This crate never
/// reads DNG files itself.
pub fn import_dng_embedded(packet: &[u8]) -> Result<XmpImport, XmpError> {
    import_packet(XmpProvenance::DngEmbedded, packet)
}

/// Import every XMP source of one location: each adjacent sidecar and, for a
/// DNG, the embedded packet supplied by the metadata layer.
pub fn import_location(
    raw_path: &Path,
    dng_embedded: Option<&[u8]>,
    classifier: &impl EntryClassifier,
    matcher: &impl FileNameMatcher,
) -> Result<LocationImport, XmpError> {
    if dng_embedded.is_some() && !is_dng(raw_path) {
        return Err(XmpError::EmbeddedXmpRequiresDng);
    }
    let mut result = LocationImport::default();
    let (candidates, failures) = scan_sidecars(raw_path, classifier, matcher)?;
    result.failures = failures;
    for candidate in candidates {
        match import_sidecar(&candidate, classifier) {
            Ok(import) => result.imports.push(import),
            Err(error) => result.failures.push(ImportFailure {
                provenance: candidate.provenance(),
                error,
            }),
        }
    }
    if let Some(packet) = dng_embedded {
        match import_dng_embedded(packet) {
            Ok(import) => result.imports.push(import),
            Err(error) => result.failures.push(ImportFailure {
                provenance: XmpProvenance::DngEmbedded,
                error,
            }),
        }
    }
    Ok(result)
}

fn is_dng(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dng"))
}

fn import_packet(provenance: XmpProvenance, packet: &[u8]) -> Result<XmpImport, XmpError> {
    let parsed = parse_keywords_with_salvage(packet)?;
    let digest = blake3::hash(packet);
    Ok(XmpImport {
        provenance,
        packet_hash: ContentHash::blake3(*digest.as_bytes(), packet.len() as u64),
        keywords: parsed.keywords,
        diagnostic: parsed.diagnostic,
    })
}

fn read_sidecar(path: &Path, classifier: &impl EntryClassifier) -> Result<Vec<u8>, XmpError> {
    let too_large = XmpError::TooLarge {
        limit: MAX_PACKET_BYTES,
    };
    let metadata = fs::symlink_metadata(path)?;
    match classifier.classify(&metadata) {
        EntryClass::File => {}
        EntryClass::CloudPlaceholder => return Err(XmpError::SidecarNotLocal),
        _ => return Err(XmpError::NotRegularFile),
    }
    if metadata.len() > MAX_PACKET_BYTES {
        return Err(too_large);
    }
    let mut packet = Vec::new();
    let file = File::open(path)?;
    // A changed or replaced entry is never trusted solely from the earlier
    // directory listing. The platform classifier is re-applied to the handle.
    let opened = file.metadata()?;
    match classifier.classify(&opened) {
        EntryClass::File => {}
        EntryClass::CloudPlaceholder => return Err(XmpError::SidecarNotLocal),
        _ => return Err(XmpError::NotRegularFile),
    }
    if opened.len() != metadata.len() || opened.modified()? != metadata.modified()? {
        return Err(XmpError::ChangedDuringRead);
    }
    (&file)
        .take(MAX_PACKET_BYTES + 1)
        .read_to_end(&mut packet)?;
    if packet.len() as u64 > MAX_PACKET_BYTES {
        return Err(too_large);
    }
    let after = file.metadata()?;
    if after.len() != opened.len() || after.modified()? != opened.modified()? {
        return Err(XmpError::ChangedDuringRead);
    }
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use mochi_core::FileNameMatcher;

    use super::{SidecarConvention, sidecar_convention};

    struct ExactNames;

    impl FileNameMatcher for ExactNames {
        fn equivalent(&self, _directory: &Path, left: &OsStr, right: &OsStr) -> bool {
            left == right
        }
    }

    fn convention(raw: &str, candidate: &str) -> Option<SidecarConvention> {
        sidecar_convention(
            Path::new("."),
            OsStr::new(raw),
            OsStr::new(candidate),
            &ExactNames,
        )
    }

    #[test]
    fn matches_both_sidecar_names() {
        assert_eq!(
            convention("IMG_0001.CR3", "IMG_0001.xmp"),
            Some(SidecarConvention::Lightroom)
        );
        assert_eq!(
            convention("IMG_0001.CR3", "IMG_0001.XMP"),
            Some(SidecarConvention::Lightroom)
        );
        assert_eq!(
            convention("IMG_0001.CR3", "IMG_0001.CR3.xmp"),
            Some(SidecarConvention::Darktable)
        );
        assert_eq!(
            convention("a.b.nef", "a.b.xmp"),
            Some(SidecarConvention::Lightroom)
        );
        assert_eq!(
            convention("a.b.nef", "a.b.nef.Xmp"),
            Some(SidecarConvention::Darktable)
        );
    }

    #[test]
    fn ignores_unrelated_names() {
        for candidate in [
            "IMG_0001.JPG.xmp",
            "IMG_0001.cr3.xmp",
            "img_0001.xmp",
            "IMG_00011.xmp",
            "IMG_0001_01.CR3.xmp",
            "IMG_0001.acr",
            "IMG_0001.CR3",
            "IMG_0001",
            ".xmp",
            "IMG_0001.xmp.bak",
        ] {
            assert_eq!(convention("IMG_0001.CR3", candidate), None, "{candidate}");
        }
    }
}

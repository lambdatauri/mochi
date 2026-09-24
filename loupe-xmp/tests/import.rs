use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use loupe_core::{EntryClass, EntryClassifier, FileNameMatcher};
use loupe_xmp::{
    SidecarConvention, XmpDiagnostic, XmpError, XmpProvenance, discover_sidecars,
    import_dng_embedded, import_location,
};

struct TestClassifier;

struct ExactNames;

impl FileNameMatcher for ExactNames {
    fn equivalent(
        &self,
        _directory: &Path,
        left: &std::ffi::OsStr,
        right: &std::ffi::OsStr,
    ) -> bool {
        left == right
    }
}

struct AsciiInsensitiveNames;

impl FileNameMatcher for AsciiInsensitiveNames {
    fn equivalent(
        &self,
        _directory: &Path,
        left: &std::ffi::OsStr,
        right: &std::ffi::OsStr,
    ) -> bool {
        left.to_str()
            .zip(right.to_str())
            .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
    }
}

impl EntryClassifier for TestClassifier {
    fn classify(&self, metadata: &std::fs::Metadata) -> EntryClass {
        let kind = metadata.file_type();
        if kind.is_symlink() {
            EntryClass::Link
        } else if kind.is_file() {
            EntryClass::File
        } else if kind.is_dir() {
            EntryClass::Directory
        } else {
            EntryClass::Other
        }
    }
}

struct PlaceholderClassifier;

impl EntryClassifier for PlaceholderClassifier {
    fn classify(&self, metadata: &std::fs::Metadata) -> EntryClass {
        if metadata.is_file() {
            EntryClass::CloudPlaceholder
        } else {
            TestClassifier.classify(metadata)
        }
    }
}

fn packet(flat: &[&str], hierarchical: &[&str]) -> String {
    let items = |values: &[&str]| -> String {
        values
            .iter()
            .map(|value| format!("<rdf:li>{value}</rdf:li>"))
            .collect()
    };
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/">
   <dc:subject><rdf:Bag>{}</rdf:Bag></dc:subject>
   <lr:hierarchicalSubject><rdf:Bag>{}</rdf:Bag></lr:hierarchicalSubject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
        items(flat),
        items(hierarchical)
    )
}

fn directory_listing(directory: &Path) -> BTreeSet<(String, Vec<u8>)> {
    fs::read_dir(directory)
        .expect("list")
        .map(|entry| {
            let entry = entry.expect("entry");
            let bytes = fs::read(entry.path()).unwrap_or_default();
            (entry.file_name().to_string_lossy().into_owned(), bytes)
        })
        .collect()
}

#[test]
fn imports_both_sidecar_names_with_separate_provenance() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG_0001.CR3");
    fs::write(&raw, b"raw bytes").expect("raw");
    fs::write(directory.path().join("IMG_0001.JPG"), b"jpeg").expect("jpeg");
    fs::write(
        directory.path().join("IMG_0001.xmp"),
        packet(&["Paris"], &["Places|France|Paris"]),
    )
    .expect("lightroom");
    fs::write(
        directory.path().join("IMG_0001.CR3.xmp"),
        packet(&["Night"], &[]),
    )
    .expect("darktable");
    fs::write(
        directory.path().join("IMG_0001.JPG.xmp"),
        packet(&["Not mine"], &[]),
    )
    .expect("jpeg sidecar");
    fs::write(
        directory.path().join("IMG_0002.xmp"),
        packet(&["Other"], &[]),
    )
    .expect("other");

    let before = directory_listing(directory.path());
    let result = import_location(&raw, None, &TestClassifier, &ExactNames).expect("import");
    assert_eq!(
        directory_listing(directory.path()),
        before,
        "import wrote to disk"
    );

    assert!(result.failures.is_empty(), "{:?}", result.failures);
    assert_eq!(result.imports.len(), 2);
    let lightroom = &result.imports[0];
    let darktable = &result.imports[1];
    assert_eq!(
        lightroom.provenance,
        XmpProvenance::Sidecar {
            convention: SidecarConvention::Lightroom,
            path: directory.path().join("IMG_0001.xmp"),
        }
    );
    assert_eq!(
        darktable.provenance,
        XmpProvenance::Sidecar {
            convention: SidecarConvention::Darktable,
            path: directory.path().join("IMG_0001.CR3.xmp"),
        }
    );
    assert_eq!(lightroom.keywords.flat[0].display_value, "Paris");
    assert_eq!(
        lightroom.keywords.hierarchical[0].hierarchy,
        ["Places", "France", "Paris"]
    );
    assert_eq!(darktable.keywords.flat[0].display_value, "Night");
    assert_ne!(lightroom.packet_hash, darktable.packet_hash);
    assert!(lightroom.is_clean_lightroom_sidecar());
    assert!(!darktable.is_clean_lightroom_sidecar());
}

#[test]
fn single_convention_and_no_sidecar_are_supported() {
    let directory = tempfile::tempdir().expect("tempdir");
    let only_darktable = directory.path().join("A.NEF");
    let none = directory.path().join("B.NEF");
    fs::write(&only_darktable, b"raw").expect("raw");
    fs::write(&none, b"raw").expect("raw");
    fs::write(directory.path().join("A.NEF.xmp"), packet(&["x"], &[])).expect("sidecar");

    let found = discover_sidecars(&only_darktable, &TestClassifier, &ExactNames).expect("discover");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].convention(), SidecarConvention::Darktable);

    let result = import_location(&none, None, &TestClassifier, &ExactNames).expect("import");
    assert!(result.imports.is_empty());
    assert!(result.failures.is_empty());
}

#[test]
fn platform_matcher_controls_case_sensitive_sidecar_lookup() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG.CR3");
    fs::write(&raw, b"raw").expect("raw");
    fs::write(directory.path().join("img.xmp"), packet(&["Matched"], &[])).expect("sidecar");

    assert!(
        import_location(&raw, None, &TestClassifier, &ExactNames)
            .expect("exact")
            .imports
            .is_empty()
    );
    let insensitive =
        import_location(&raw, None, &TestClassifier, &AsciiInsensitiveNames).expect("insensitive");
    assert_eq!(insensitive.imports.len(), 1);
    assert_eq!(
        insensitive.imports[0].keywords.flat[0].display_value,
        "Matched"
    );
}

#[test]
fn ownership_requires_a_raw_path() {
    let directory = tempfile::tempdir().expect("tempdir");
    let jpeg = directory.path().join("IMG_0001.JPG");
    fs::write(&jpeg, b"jpeg").expect("jpeg");
    fs::write(directory.path().join("IMG_0001.xmp"), packet(&["x"], &[])).expect("sidecar");

    assert!(matches!(
        discover_sidecars(&jpeg, &TestClassifier, &ExactNames),
        Err(XmpError::NotRawPath)
    ));
    assert!(matches!(
        import_location(&jpeg, None, &TestClassifier, &ExactNames),
        Err(XmpError::NotRawPath)
    ));
}

#[test]
fn shared_basename_raws_do_not_claim_one_lightroom_sidecar() {
    let directory = tempfile::tempdir().expect("tempdir");
    let cr3 = directory.path().join("IMG.CR3");
    let dng = directory.path().join("IMG.DNG");
    fs::write(&cr3, b"raw").expect("cr3");
    fs::write(&dng, b"dng").expect("dng");
    fs::write(directory.path().join("IMG.xmp"), packet(&["Shared"], &[])).expect("lightroom");
    fs::write(
        directory.path().join("IMG.CR3.xmp"),
        packet(&["Specific"], &[]),
    )
    .expect("darktable");

    for raw in [&cr3, &dng] {
        let result = import_location(raw, None, &TestClassifier, &ExactNames).expect("import");
        assert_eq!(result.failures.len(), 1);
        assert!(matches!(result.failures[0].error, XmpError::AmbiguousOwner));
        if raw == &cr3 {
            assert_eq!(result.imports.len(), 1);
            assert_eq!(result.imports[0].keywords.flat[0].display_value, "Specific");
        } else {
            assert!(result.imports.is_empty());
        }
    }
}

#[test]
fn directories_named_like_sidecars_are_skipped() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG.ARW");
    fs::write(&raw, b"raw").expect("raw");
    fs::create_dir(directory.path().join("IMG.xmp")).expect("dir");

    assert!(
        discover_sidecars(&raw, &TestClassifier, &ExactNames)
            .expect("discover")
            .is_empty()
    );
}

#[test]
fn online_only_sidecars_are_not_opened() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG.CR3");
    fs::write(&raw, b"raw").expect("raw");
    let sidecar = directory.path().join("IMG.xmp");
    fs::write(&sidecar, packet(&["Private"], &[])).expect("sidecar");

    let result = import_location(&raw, None, &PlaceholderClassifier, &ExactNames).expect("import");
    assert!(result.imports.is_empty());
    assert_eq!(result.failures.len(), 1);
    assert!(matches!(
        result.failures[0].error,
        XmpError::SidecarNotLocal
    ));
}

#[test]
fn malformed_sidecar_does_not_hide_other_sources() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG.DNG");
    fs::write(&raw, b"dng").expect("raw");
    let broken = directory.path().join("IMG.xmp");
    fs::write(&broken, "<x:xmpmeta").expect("broken");
    fs::write(directory.path().join("IMG.DNG.xmp"), "").expect("empty");

    let embedded = packet(&["Embedded"], &["Loupe|Embedded"]);
    let result = import_location(
        &raw,
        Some(embedded.as_bytes()),
        &TestClassifier,
        &ExactNames,
    )
    .expect("import");

    assert_eq!(result.imports.len(), 1);
    assert_eq!(result.imports[0].provenance, XmpProvenance::DngEmbedded);
    assert_eq!(result.failures.len(), 2);
    assert!(matches!(result.failures[0].error, XmpError::Malformed));
    assert!(matches!(result.failures[1].error, XmpError::Empty));
    assert_eq!(fs::read(&broken).expect("read"), b"<x:xmpmeta");
}

#[test]
fn failed_sidecar_directory_does_not_hide_supplied_dng_xmp() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("missing-folder").join("IMG.DNG");
    let embedded = packet(&["Embedded"], &[]);

    let result = import_location(
        &raw,
        Some(embedded.as_bytes()),
        &TestClassifier,
        &ExactNames,
    )
    .expect("import");
    assert_eq!(result.imports.len(), 1);
    assert_eq!(result.imports[0].keywords.flat[0].display_value, "Embedded");
    assert_eq!(result.failures.len(), 1);
    assert!(matches!(result.failures[0].error, XmpError::Io(_)));
}

#[test]
fn malformed_sidecar_salvages_keywords_but_never_becomes_writeback_eligible() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG.CR3");
    fs::write(&raw, b"raw").expect("raw");
    let sidecar = directory.path().join("IMG.xmp");
    let broken = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:subject><rdf:Bag><rdf:li>Recovered</rdf:li><rdf:li>Broken"#;
    fs::write(&sidecar, broken).expect("sidecar");

    let before = directory_listing(directory.path());
    let result = import_location(&raw, None, &TestClassifier, &ExactNames).expect("import");
    assert_eq!(directory_listing(directory.path()), before);
    assert!(result.failures.is_empty());
    assert_eq!(result.imports.len(), 1);
    let imported = &result.imports[0];
    assert_eq!(imported.keywords.flat[0].display_value, "Recovered");
    assert_eq!(imported.diagnostic, Some(XmpDiagnostic::Malformed));
    assert!(!imported.is_clean_lightroom_sidecar());
}

#[test]
fn dng_embedded_bytes_are_imported_with_their_own_provenance() {
    let mut bytes = b"\xEF\xBB\xBF<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>".to_vec();
    bytes.extend_from_slice(packet(&["Dune", "dune"], &["Places|Sahara"]).as_bytes());
    bytes.extend_from_slice(b"<?xpacket end=\"w\"?>\0\0\0\0");

    let import = import_dng_embedded(&bytes).expect("import");
    assert_eq!(import.provenance, XmpProvenance::DngEmbedded);
    assert_eq!(import.packet_hash.byte_length, bytes.len() as u64);
    assert_eq!(import.packet_hash.digest, *blake3::hash(&bytes).as_bytes());
    assert_eq!(import.keywords.flat.len(), 1);
    assert_eq!(import.keywords.flat[0].display_value, "Dune");
    assert_eq!(
        import.keywords.hierarchical[0].normalized_value,
        "places|sahara"
    );

    assert!(matches!(
        import_dng_embedded(b"<!DOCTYPE x [<!ENTITY e SYSTEM \"http://example.com/\">]><x/>"),
        Err(XmpError::DtdForbidden)
    ));
}

#[test]
fn embedded_xmp_is_refused_for_proprietary_raw() {
    let directory = tempfile::tempdir().expect("tempdir");
    let raw = directory.path().join("IMG.CR3");
    fs::write(&raw, b"raw").expect("raw");
    let embedded = packet(&["x"], &[]);

    assert!(matches!(
        import_location(
            &raw,
            Some(embedded.as_bytes()),
            &TestClassifier,
            &ExactNames
        ),
        Err(XmpError::EmbeddedXmpRequiresDng)
    ));
}

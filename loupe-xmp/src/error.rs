use thiserror::Error;

/// Why an XMP packet or sidecar could not be imported. Messages never include
/// user paths or keyword text.
#[derive(Debug, Error)]
pub enum XmpError {
    #[error("sidecar discovery requires a RAW or DNG file path")]
    NotRawPath,
    #[error("embedded XMP is only imported for DNG files")]
    EmbeddedXmpRequiresDng,
    #[error("XMP sidecar is not a regular file")]
    NotRegularFile,
    #[error("XMP sidecar is an online-only cloud placeholder")]
    SidecarNotLocal,
    #[error("XMP sidecar could belong to more than one RAW file")]
    AmbiguousOwner,
    #[error("XMP sidecar changed while it was being read")]
    ChangedDuringRead,
    #[error("XMP packet is empty")]
    Empty,
    #[error("XMP packet exceeds {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("XMP packet exceeds parser complexity limits")]
    ComplexityLimit,
    #[error("XMP packet is not valid UTF-8")]
    NotUtf8,
    #[error("XMP packet contains a document type declaration")]
    DtdForbidden,
    #[error("XMP packet references an undeclared entity")]
    EntityForbidden,
    #[error("malformed XMP packet")]
    Malformed,
    #[error("XML document contains no RDF metadata")]
    MissingRdf,
    #[error("failed to read XMP sidecar")]
    Io(#[from] std::io::Error),
}

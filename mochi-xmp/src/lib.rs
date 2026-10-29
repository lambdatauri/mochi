//! Read-only XMP keyword import for Lightroom interoperability.
//!
//! This crate never writes photos or sidecars and never touches the network.
//! XML is parsed with DTD processing disabled, so entity declarations and
//! external entities are refused rather than resolved.

#![forbid(unsafe_code)]

mod error;
mod keyword;
mod parse;
mod salvage;
mod sidecar;

pub use error::XmpError;
pub use keyword::{HIERARCHY_SEPARATOR, Keyword, normalize_keyword};
pub use parse::{
    DC_NS, LIGHTROOM_NS, MAX_PACKET_BYTES, ParsedXmp, RDF_NS, XmpDiagnostic, XmpKeywords,
    parse_keywords, parse_keywords_with_salvage,
};
pub use sidecar::{
    ImportFailure, LocationImport, SidecarCandidate, SidecarConvention, XmpImport, XmpProvenance,
    discover_sidecars, import_dng_embedded, import_location, import_sidecar, sidecar_convention,
};

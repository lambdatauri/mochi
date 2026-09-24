//! Source discovery, full-file hashing, and reconciliation.
//!
//! This crate depends only on `loupe-core` contracts. Platform adapters supply
//! file identity, entry classification, and path encoding; persistence
//! supplies a [`loupe_core::LocationRepository`].

mod hash;
mod limiter;
mod reconcile;
mod walk;

pub use hash::{HashError, StreamingContentHasher};
pub use limiter::{HashLimiter, HashLimits, HashPermit};
pub use reconcile::{
    HashJobError, HashOutcome, ReconcileCounts, ReconcileError, ReconcileOutcome, SourceScan,
    hash_location, reconcile_source,
};
pub use walk::{DiscoveredFile, Discovery, WalkError, WalkReport, walk_source};

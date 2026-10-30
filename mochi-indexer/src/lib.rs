//! Source discovery, full-file hashing, and reconciliation.
//!
//! This crate depends only on `mochi-core` contracts. Platform adapters supply
//! file identity, entry classification, and path encoding; persistence
//! supplies a [`mochi_core::LocationRepository`].

mod hash;
mod limiter;
mod reconcile;
mod throughput;
mod walk;

pub use hash::{HashError, StreamingContentHasher};
pub use limiter::{Work, WorkLimiter, WorkLimits, WorkPermit, host_parallelism};
pub use reconcile::{
    HashJobError, HashOutcome, ReconcileCounts, ReconcileError, ReconcileOutcome, SourceScan,
    hash_location, reconcile_source,
};
pub use throughput::{HashThroughput, Throughput};
pub use walk::{DiscoveredFile, Discovery, WalkError, WalkReport, walk_source};

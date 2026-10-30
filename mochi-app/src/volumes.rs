//! The volume a path is on and its medium, for the shared work limiter
//! (ADR 0016, ADR 0028). Media are detected once per volume, because
//! detecting one lists the mounted disks.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use mochi_core::StorageMedium;
use mochi_platform::{storage_medium, volume_key};

#[derive(Debug, Default)]
pub(crate) struct VolumeMedia(Mutex<HashMap<u64, StorageMedium>>);

impl VolumeMedia {
    /// The volume key of `path` and that volume's medium.
    pub(crate) fn locate(&self, path: &Path) -> io::Result<(u64, StorageMedium)> {
        let volume = volume_key(path)?;
        let mut media = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let medium = *media
            .entry(volume)
            .or_insert_with(|| storage_medium(path).unwrap_or_default());
        Ok((volume, medium))
    }
}

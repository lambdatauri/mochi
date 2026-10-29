//! Full-file BLAKE3 hashing that refuses results from a file changing mid-read.

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::Path;
use std::time::SystemTime;

use mochi_core::{ContentHash, ContentHasher};
use thiserror::Error;

const BUFFER_SIZE: usize = 1024 * 1024;

#[derive(Debug, Error)]
pub enum HashError {
    #[error("file I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("source is not a regular file")]
    NotRegularFile,
    #[error("source changed while hashing")]
    ChangedDuringHash,
}

/// Reads originals without write access. Hash reuse is deliberately outside this component.
#[derive(Default)]
pub struct StreamingContentHasher;

impl ContentHasher for StreamingContentHasher {
    type Error = HashError;

    fn hash_path(
        &self,
        path: &Path,
        progress: &mut dyn FnMut(u64),
    ) -> Result<ContentHash, Self::Error> {
        // Windows cannot open a directory as a file, so classify first; the
        // check after opening still catches a swap in between.
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(HashError::NotRegularFile);
        }
        let mut file = File::open(path)?;
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(HashError::NotRegularFile);
        }
        let before_modified = before.modified()?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0_u8; BUFFER_SIZE];
        let mut bytes_read = 0_u64;

        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            bytes_read += count as u64;
            progress(bytes_read);
        }

        // Check both the open handle and the location: either can change during a scan.
        let after_handle = file.metadata()?;
        let after_path = fs::metadata(path)?;
        if bytes_read != before.len()
            || changed(&before, before_modified, &after_handle)?
            || changed(&before, before_modified, &after_path)?
        {
            return Err(HashError::ChangedDuringHash);
        }

        Ok(ContentHash::blake3(
            *hasher.finalize().as_bytes(),
            bytes_read,
        ))
    }
}

fn changed(before: &Metadata, before_modified: SystemTime, after: &Metadata) -> io::Result<bool> {
    Ok(!after.is_file() || before.len() != after.len() || before_modified != after.modified()?)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    use mochi_core::ContentHasher;

    use super::{HashError, StreamingContentHasher};

    #[test]
    fn hashes_every_byte_and_reuses_identity_across_copy_and_rename() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.raw");
        let copy = directory.path().join("copy.raw");
        let renamed = directory.path().join("renamed.raw");
        let bytes = vec![42_u8; 2 * 1024 * 1024 + 17];
        fs::write(&first, &bytes).unwrap();
        fs::copy(&first, &copy).unwrap();

        let hasher = StreamingContentHasher;
        let mut progress = Vec::new();
        let original = hasher
            .hash_path(&first, &mut |bytes_read| progress.push(bytes_read))
            .unwrap();
        assert_eq!(original.digest, *blake3::hash(&bytes).as_bytes());
        assert_eq!(original.byte_length, bytes.len() as u64);
        assert_eq!(progress, vec![1_048_576, 2_097_152, 2_097_169]);
        assert_eq!(original, hasher.hash_path(&copy, &mut |_| {}).unwrap());

        fs::rename(&first, &renamed).unwrap();
        assert_eq!(original, hasher.hash_path(&renamed, &mut |_| {}).unwrap());
    }

    #[test]
    fn discards_hash_when_file_changes_during_read() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("changing.raw");
        fs::write(&path, vec![7_u8; 2 * 1024 * 1024]).unwrap();

        let mut changed = false;
        let result = StreamingContentHasher.hash_path(&path, &mut |_| {
            if !changed {
                OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(&[9])
                    .unwrap();
                changed = true;
            }
        });
        assert!(matches!(result, Err(HashError::ChangedDuringHash)));
    }

    #[test]
    fn rejects_directories() {
        let directory = tempfile::tempdir().unwrap();
        let result = StreamingContentHasher.hash_path(directory.path(), &mut |_| {});
        assert!(matches!(result, Err(HashError::NotRegularFile)));
    }
}

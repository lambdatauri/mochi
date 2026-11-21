//! Recursive source discovery that never follows links or recalls cloud content.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mochi_core::{EntryClass, EntryClassifier, is_image_candidate};
use thiserror::Error;

/// A RAW candidate beneath a source root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscoveredFile {
    /// Path relative to the source root; the persisted location identity.
    pub relative_path: PathBuf,
    pub absolute_path: PathBuf,
    /// Size reported by the directory listing, for progress estimates only;
    /// hashing measures the file itself.
    pub byte_length: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Discovery {
    Candidate(DiscoveredFile),
    /// A RAW candidate whose content is not local. It is not read, but a known
    /// location stays retained rather than being reported missing.
    Placeholder(DiscoveredFile),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WalkReport {
    pub candidates: u64,
    pub skipped_placeholders: u64,
    /// Placeholder directories are not listed, so their contents are unknown.
    pub skipped_placeholder_directories: u64,
    pub skipped_links: u64,
    pub unreadable_directories: u64,
    pub unreadable_entries: u64,
}

impl WalkReport {
    /// Only a complete walk may mark unseen locations missing: anything the
    /// walk could not see might still exist.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.unreadable_directories == 0
            && self.unreadable_entries == 0
            && self.skipped_placeholder_directories == 0
    }
}

#[derive(Debug, Error)]
pub enum WalkError<E> {
    #[error("source root is unavailable: {0}")]
    RootUnavailable(io::Error),
    #[error("scan was cancelled")]
    Cancelled,
    #[error(transparent)]
    Visit(E),
}

/// Walk `root` depth-first in name order, reporting RAW candidates to `visit`.
/// The root itself may be reached through a link chosen by the user; nothing
/// beneath it is followed. Unreadable directories and entries are counted,
/// not fatal.
pub fn walk_source<C, E>(
    root: &Path,
    classifier: &C,
    cancel: &AtomicBool,
    visit: &mut dyn FnMut(Discovery) -> Result<(), E>,
) -> Result<WalkReport, WalkError<E>>
where
    C: EntryClassifier + ?Sized,
{
    let root_metadata = fs::metadata(root).map_err(WalkError::RootUnavailable)?;
    if !root_metadata.is_dir() {
        return Err(WalkError::RootUnavailable(io::Error::new(
            io::ErrorKind::NotADirectory,
            "source root is not a directory",
        )));
    }
    let mut report = WalkReport::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative_directory) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(WalkError::Cancelled);
        }
        let Ok(entries) = fs::read_dir(root.join(&relative_directory)) else {
            report.unreadable_directories += 1;
            continue;
        };
        let mut children = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                report.unreadable_entries += 1;
                continue;
            };
            // Directory-entry metadata never follows a final link.
            let Ok(metadata) = entry.metadata() else {
                report.unreadable_entries += 1;
                continue;
            };
            let class = match classifier.classify(&metadata) {
                EntryClass::CloudPlaceholder if metadata.is_dir() => {
                    report.skipped_placeholder_directories += 1;
                    continue;
                }
                class => class,
            };
            children.push((entry.file_name(), class, metadata.len()));
        }
        children.sort_by(|(first, ..), (second, ..)| first.cmp(second));

        let mut directories = Vec::new();
        for (name, class, byte_length) in children {
            let relative_path = relative_directory.join(&name);
            match class {
                EntryClass::Directory => directories.push(relative_path),
                EntryClass::Link => report.skipped_links += 1,
                EntryClass::CloudPlaceholder | EntryClass::File if !is_image_candidate(&name) => {}
                EntryClass::CloudPlaceholder => {
                    report.skipped_placeholders += 1;
                    let file = discovered(root, relative_path, byte_length);
                    visit(Discovery::Placeholder(file)).map_err(WalkError::Visit)?;
                }
                EntryClass::File => {
                    report.candidates += 1;
                    let file = discovered(root, relative_path, byte_length);
                    visit(Discovery::Candidate(file)).map_err(WalkError::Visit)?;
                }
                EntryClass::Other => {}
            }
        }
        // Push in reverse so the stack visits directories in name order.
        pending.extend(directories.into_iter().rev());
    }
    Ok(report)
}

fn discovered(root: &Path, relative_path: PathBuf, byte_length: u64) -> DiscoveredFile {
    DiscoveredFile {
        absolute_path: root.join(&relative_path),
        relative_path,
        byte_length,
    }
}

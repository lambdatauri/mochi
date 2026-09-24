//! Directory-entry classification for source scanning.

use std::fs::Metadata;

use loupe_core::{EntryClass, EntryClassifier};

/// Classifies entries from metadata read without following links. Directory
/// listings supply this metadata on every platform, so classifying a cloud
/// placeholder never recalls its content.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeEntryClassifier;

impl EntryClassifier for NativeEntryClassifier {
    fn classify(&self, metadata: &Metadata) -> EntryClass {
        let file_type = metadata.file_type();
        // On Windows `is_symlink` covers symbolic links and junctions (all
        // name-surrogate reparse points).
        if file_type.is_symlink() {
            EntryClass::Link
        } else if is_cloud_placeholder(metadata) {
            EntryClass::CloudPlaceholder
        } else if file_type.is_dir() {
            EntryClass::Directory
        } else if file_type.is_file() {
            EntryClass::File
        } else {
            EntryClass::Other
        }
    }
}

/// OneDrive Files On-Demand, Dropbox, and other Cloud Files API providers mark
/// content that is not local; opening or reading it triggers a download. A
/// directory marked recall-on-open is skipped too, since listing it would
/// hydrate it.
#[cfg(windows)]
fn is_cloud_placeholder(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    metadata.file_attributes()
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

/// iCloud Drive and File Provider extensions mark evicted files dataless.
#[cfg(target_os = "macos")]
fn is_cloud_placeholder(metadata: &Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;

    const SF_DATALESS: u32 = 0x4000_0000;
    metadata.st_flags() & SF_DATALESS != 0
}

#[cfg(not(any(windows, target_os = "macos")))]
fn is_cloud_placeholder(_metadata: &Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::fs;

    use loupe_core::{EntryClass, EntryClassifier};

    use super::NativeEntryClassifier;

    #[test]
    fn classifies_files_directories_and_links_without_following_links() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("a.raw");
        let nested = directory.path().join("nested");
        fs::write(&file, b"x").unwrap();
        fs::create_dir(&nested).unwrap();
        let classify = |path: &std::path::Path| {
            NativeEntryClassifier.classify(&fs::symlink_metadata(path).unwrap())
        };
        assert_eq!(classify(&file), EntryClass::File);
        assert_eq!(classify(&nested), EntryClass::Directory);

        #[cfg(unix)]
        {
            let file_link = directory.path().join("file-link.raw");
            let dir_link = directory.path().join("dir-link");
            std::os::unix::fs::symlink(&file, &file_link).unwrap();
            std::os::unix::fs::symlink(&nested, &dir_link).unwrap();
            assert_eq!(classify(&file_link), EntryClass::Link);
            assert_eq!(classify(&dir_link), EntryClass::Link);
        }
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_not_indexed() {
        let directory = tempfile::tempdir().unwrap();
        let socket_path = directory.path().join("socket");
        let _socket = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        assert_eq!(
            NativeEntryClassifier.classify(&fs::symlink_metadata(&socket_path).unwrap()),
            EntryClass::Other
        );
    }
}

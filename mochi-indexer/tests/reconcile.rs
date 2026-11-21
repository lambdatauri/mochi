//! End-to-end reconciliation against the real SQLite repository and native adapters.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use mochi_core::{JobKind, PathCodec};
use mochi_db::{Database, LibraryCounts, hash_request_from_payload};
use mochi_indexer::{
    Discovery, HashOutcome, ReconcileError, ReconcileOutcome, SourceScan, StreamingContentHasher,
    hash_location, reconcile_source, walk_source,
};
use mochi_platform::{
    NativeEntryClassifier, NativeFileIdentityProvider, NativePathCodec, path_key,
};

struct Library {
    _directory: tempfile::TempDir,
    root: PathBuf,
    database: Database,
    source: uuid::Uuid,
}

impl Library {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("photos");
        fs::create_dir(&root).unwrap();
        let mut database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let source = database
            .add_source(&path_key(&root), &root.to_string_lossy())
            .unwrap();
        Self {
            _directory: directory,
            root,
            database,
            source,
        }
    }

    fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn identity(&self) -> NativeFileIdentityProvider {
        NativeFileIdentityProvider::for_source_root(&self.root)
            .unwrap_or_else(|_| NativeFileIdentityProvider::untrusted())
    }

    fn reconcile_with(
        &mut self,
        identity: &NativeFileIdentityProvider,
        cancel: &AtomicBool,
    ) -> Result<ReconcileOutcome, ReconcileError> {
        reconcile_source(SourceScan {
            source_id: self.source,
            root: &self.root,
            repository: &mut self.database,
            identity,
            classifier: &NativeEntryClassifier,
            codec: &NativePathCodec,
            cancel,
            now: 0,
            quick: false,
        })
    }

    fn reconcile(&mut self) -> ReconcileOutcome {
        let identity = self.identity();
        self.reconcile_with(&identity, &AtomicBool::new(false))
            .unwrap()
    }

    /// Run every queued hashing job, as the job runner will.
    fn run_hash_jobs(&mut self) -> Vec<HashOutcome> {
        let identity = self.identity();
        let mut outcomes = Vec::new();
        // Registration also queues preview jobs; only hashing is run here.
        while let Some(claim) = self
            .database
            .claim_job_of_kind(JobKind::FullFileHashing, 0, 60)
            .unwrap()
        {
            let request = hash_request_from_payload(&claim.payload_json).unwrap();
            let relative = NativePathCodec.decode(&request.relative_path).unwrap();
            // The scan records each file's size for progress estimates.
            if let Ok(metadata) = std::fs::metadata(self.root.join(&relative)) {
                assert_eq!(request.byte_length, Some(metadata.len()));
            }
            let outcome = hash_location(
                &request,
                &self.root.join(relative),
                &mut self.database,
                &StreamingContentHasher,
                &identity,
                &mut |_| {},
            )
            .unwrap();
            assert!(self.database.complete_job(&claim, 0).unwrap());
            outcomes.push(outcome);
        }
        outcomes
    }
}

fn completed(
    outcome: ReconcileOutcome,
) -> (mochi_indexer::ReconcileCounts, mochi_core::ScanSummary) {
    match outcome {
        ReconcileOutcome::Completed {
            counts, summary, ..
        } => (counts, summary),
        other => panic!("expected a completed scan, got {other:?}"),
    }
}

#[test]
fn walk_selects_raw_candidates_files_first_in_name_order_without_following_links() {
    let library = Library::new();
    library.write("b.NEF", b"b");
    library.write("a.cr3", b"a");
    library.write("notes.txt", b"n");
    library.write("a.cr3.xmp", b"x");
    library.write("2026/trip/c.dng", b"c");
    library.write("2025/d.arw", b"d");
    library.write("2026/trip/c-edit.TIF", b"t");
    library.write("2026/trip/c-edit.jpg", b"j");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(library.root.join("a.cr3"), library.root.join("link.cr3"))
            .unwrap();
        std::os::unix::fs::symlink(library.root.join("2025"), library.root.join("linked-dir"))
            .unwrap();
    }

    let mut seen = Vec::new();
    let report = walk_source(
        &library.root,
        &NativeEntryClassifier,
        &AtomicBool::new(false),
        &mut |discovery| {
            match discovery {
                Discovery::Candidate(file) => seen.push(file.relative_path),
                Discovery::Placeholder(_) => panic!("no placeholders on this filesystem"),
            }
            Ok::<_, std::convert::Infallible>(())
        },
    )
    .unwrap();

    let expected: Vec<PathBuf> = [
        "a.cr3",
        "b.NEF",
        "2025/d.arw",
        "2026/trip/c-edit.TIF",
        "2026/trip/c.dng",
    ]
    .iter()
    .map(|path| path.split('/').collect())
    .collect();
    assert_eq!(seen, expected);
    assert_eq!(report.candidates, 5);
    assert!(report.is_complete());
    #[cfg(unix)]
    assert_eq!(report.skipped_links, 2);
}

#[test]
fn scans_hash_once_collapse_duplicates_and_reuse_verified_hashes() {
    let mut library = Library::new();
    library.write("a.cr3", b"same bytes");
    library.write("copies/a-copy.cr3", b"same bytes");
    library.write("b.nef", b"other bytes");
    library.write("notes.txt", b"not a raw");

    let (counts, summary) = completed(library.reconcile());
    assert_eq!(counts.queued_hashes, 3);
    assert_eq!(counts.reused_hashes, 0);
    assert_eq!(summary.missing_locations, 0);
    let outcomes = library.run_hash_jobs();
    assert_eq!(outcomes.len(), 3);
    let assets: std::collections::HashSet<_> = outcomes
        .iter()
        .map(|outcome| match outcome {
            HashOutcome::Registered { asset_id } => *asset_id,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    // Jobs run in any order; the two identical files share one asset.
    assert_eq!(assets.len(), 2);
    assert_eq!(
        library.database.counts().unwrap(),
        LibraryCounts {
            unique_images: 2,
            file_copies: 3,
            duplicate_copies: 1,
            offline_images: 0,
            processed_images: 0,
        }
    );

    // A hard link shares the physical identity and needs no read when trusted.
    fs::hard_link(
        library.root.join("a.cr3"),
        library.root.join("hard-link.cr3"),
    )
    .unwrap();
    let trusted = library.identity().is_trusted();
    let (counts, _) = completed(library.reconcile());
    if trusted {
        assert_eq!((counts.reused_hashes, counts.queued_hashes), (4, 0));
    } else {
        // Untrusted filesystems are fully rehashed on every scan.
        assert_eq!((counts.reused_hashes, counts.queued_hashes), (0, 4));
    }
    library.run_hash_jobs();
    assert_eq!(library.database.counts().unwrap().file_copies, 4);
    assert_eq!(library.database.counts().unwrap().unique_images, 2);
}

#[test]
fn untrusted_sources_are_fully_rehashed_every_scan() {
    let mut library = Library::new();
    library.write("a.cr3", b"bytes");
    let untrusted = NativeFileIdentityProvider::untrusted();
    let cancel = AtomicBool::new(false);
    for _ in 0..2 {
        let (counts, _) = completed(library.reconcile_with(&untrusted, &cancel).unwrap());
        assert_eq!((counts.reused_hashes, counts.queued_hashes), (0, 1));
        library.run_hash_jobs();
    }
}

#[test]
fn deleted_files_become_missing_and_disconnected_roots_become_offline() {
    let mut library = Library::new();
    library.write("a.cr3", b"kept");
    library.write("b.nef", b"deleted");
    library.reconcile();
    library.run_hash_jobs();

    fs::remove_file(library.root.join("b.nef")).unwrap();
    let (_, summary) = completed(library.reconcile());
    assert_eq!(summary.missing_locations, 1);
    assert_eq!(summary.orphaned_assets, 1);
    assert_eq!(library.database.counts().unwrap().unique_images, 1);

    let unmounted = library.root.with_file_name("unmounted");
    fs::rename(&library.root, &unmounted).unwrap();
    assert_eq!(library.reconcile(), ReconcileOutcome::Offline);
    assert_eq!(
        library.database.counts().unwrap(),
        LibraryCounts {
            unique_images: 1,
            file_copies: 1,
            duplicate_copies: 0,
            offline_images: 1,
            processed_images: 0,
        }
    );

    fs::rename(&unmounted, &library.root).unwrap();
    let (_, summary) = completed(library.reconcile());
    assert_eq!(summary.missing_locations, 0);
    library.run_hash_jobs();
    assert_eq!(library.database.counts().unwrap().offline_images, 0);
}

#[test]
fn cancelled_scan_marks_nothing_missing() {
    let mut library = Library::new();
    library.write("a.cr3", b"a");
    library.reconcile();
    library.run_hash_jobs();
    fs::remove_file(library.root.join("a.cr3")).unwrap();

    let identity = library.identity();
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        library.reconcile_with(&identity, &cancel),
        Err(ReconcileError::Cancelled)
    ));
    cancel.store(false, Ordering::Relaxed);
    assert_eq!(library.database.counts().unwrap().file_copies, 1);
}

#[test]
fn file_deleted_before_its_hash_job_runs_is_reported_missing() {
    let mut library = Library::new();
    library.write("a.cr3", b"a");
    library.reconcile();
    fs::remove_file(library.root.join("a.cr3")).unwrap();
    assert_eq!(library.run_hash_jobs(), vec![HashOutcome::Missing]);
    assert_eq!(library.database.counts().unwrap().file_copies, 0);
}

#[cfg(unix)]
#[test]
fn unreadable_directory_leaves_the_scan_incomplete() {
    use std::os::unix::fs::PermissionsExt;

    let mut library = Library::new();
    library.write("a.cr3", b"a");
    library.write("private/b.nef", b"b");
    library.reconcile();
    library.run_hash_jobs();

    let private = library.root.join("private");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = fs::read_dir(&private).is_ok(); // running as root
    let outcome = library.reconcile();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
    if readable_anyway {
        return;
    }
    match outcome {
        ReconcileOutcome::Incomplete { walk, .. } => assert_eq!(walk.unreadable_directories, 1),
        other => panic!("expected an incomplete scan, got {other:?}"),
    }
    assert_eq!(library.database.counts().unwrap().file_copies, 2);
}

#[cfg(unix)]
#[test]
fn non_utf8_file_names_round_trip_through_jobs() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut library = Library::new();
    let name = OsStr::from_bytes(b"\xff\xfe.cr3");
    if fs::write(library.root.join(name), b"a").is_err() {
        return; // filesystem rejects non-UTF-8 names
    }
    library.reconcile();
    assert!(matches!(
        library.run_hash_jobs().as_slice(),
        [HashOutcome::Registered { .. }]
    ));
}

/// A local disk whose file IDs are unreliable, as exFAT is (ADR 0031).
struct PathOnlyIdentity;

impl mochi_core::FileIdentityProvider for PathOnlyIdentity {
    type Error = std::io::Error;

    fn fingerprint(
        &self,
        path: &std::path::Path,
    ) -> std::io::Result<mochi_core::FileLocatorFingerprint> {
        let mut fingerprint = NativeFileIdentityProvider::untrusted().fingerprint(path)?;
        fingerprint.reuse_by_path = true;
        Ok(fingerprint)
    }
}

fn reconcile_path_only(library: &mut Library) -> mochi_indexer::ReconcileCounts {
    let (counts, _) = completed(
        reconcile_source(SourceScan {
            source_id: library.source,
            root: &library.root,
            repository: &mut library.database,
            identity: &PathOnlyIdentity,
            classifier: &NativeEntryClassifier,
            codec: &NativePathCodec,
            cancel: &AtomicBool::new(false),
            now: 0,
            quick: false,
        })
        .unwrap(),
    );
    counts
}

#[test]
fn local_disks_without_file_ids_reuse_hashes_by_path_size_and_time() {
    use mochi_core::FileIdentityProvider as _;

    let mut library = Library::new();
    let path = library.write("a.cr3", b"first");
    library.write("b.nef", b"other");
    assert_eq!(reconcile_path_only(&mut library).queued_hashes, 2);
    library.run_hash_jobs();

    let counts = reconcile_path_only(&mut library);
    assert_eq!((counts.reused_hashes, counts.queued_hashes), (2, 0));

    // Same size, later modification time: hashed again.
    fs::write(&path, b"again").unwrap();
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    drop(file);
    let counts = reconcile_path_only(&mut library);
    assert_eq!((counts.reused_hashes, counts.queued_hashes), (1, 1));
    library.run_hash_jobs();
    assert_eq!(library.database.counts().unwrap().unique_images, 2);

    // A network or FUSE source never reuses by path.
    assert!(
        !NativeFileIdentityProvider::untrusted()
            .fingerprint(&path)
            .unwrap()
            .reuse_by_path
    );
}

/// A trusted disk read on another computer: every file reports file IDs
/// Mochi has never seen, as after importing a library (ADR 0036).
struct NewMachineIdentity;

impl mochi_core::FileIdentityProvider for NewMachineIdentity {
    type Error = std::io::Error;

    fn fingerprint(
        &self,
        path: &std::path::Path,
    ) -> std::io::Result<mochi_core::FileLocatorFingerprint> {
        let mut fingerprint = NativeFileIdentityProvider::untrusted().fingerprint(path)?;
        fingerprint.identity = Some(mochi_core::FileIdentity::from_bytes(
            uuid::Uuid::new_v4().as_bytes().to_vec(),
        ));
        Ok(fingerprint)
    }
}

fn reconcile_new_machine(library: &mut Library, quick: bool) -> mochi_indexer::ReconcileCounts {
    let (counts, _) = completed(
        reconcile_source(SourceScan {
            source_id: library.source,
            root: &library.root,
            repository: &mut library.database,
            identity: &NewMachineIdentity,
            classifier: &NativeEntryClassifier,
            codec: &NativePathCodec,
            cancel: &AtomicBool::new(false),
            now: 0,
            quick,
        })
        .unwrap(),
    );
    counts
}

#[test]
fn quick_rescans_reuse_hashes_by_path_where_file_ids_changed() {
    let mut library = Library::new();
    let path = library.write("2024/a.cr3", b"first");
    library.write("2024/b.nef", b"other");
    library.reconcile();
    library.run_hash_jobs();

    // Unknown file IDs: a normal scan hashes everything again.
    let counts = reconcile_new_machine(&mut library, false);
    assert_eq!((counts.reused_hashes, counts.queued_hashes), (0, 2));
    while let Some(claim) = library
        .database
        .claim_job_of_kind(JobKind::FullFileHashing, 0, 60)
        .unwrap()
    {
        library.database.complete_job(&claim, 0).unwrap();
    }

    // A quick rescan trusts path, size, and modification time.
    let counts = reconcile_new_machine(&mut library, true);
    assert_eq!((counts.reused_hashes, counts.queued_hashes), (2, 0));

    // A file whose modification time changed is still hashed.
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    drop(file);
    let counts = reconcile_new_machine(&mut library, true);
    assert_eq!((counts.reused_hashes, counts.queued_hashes), (1, 1));
    library.run_hash_jobs();
    assert_eq!(library.database.counts().unwrap().unique_images, 2);
}

#[test]
fn relocated_local_disks_reuse_hashes_by_path() {
    let mut library = Library::new();
    library.write("2024/a.cr3", b"first");
    library.write("2024/b.nef", b"other");
    reconcile_path_only(&mut library);
    library.run_hash_jobs();

    // The disk comes back under another mount point.
    let moved = library.root.with_file_name("elsewhere");
    fs::rename(&library.root, &moved).unwrap();
    library.root = moved;
    library
        .database
        .relocate_source(
            library.source,
            &path_key(&library.root),
            &library.root.to_string_lossy(),
            &|_, _| false,
        )
        .unwrap();
    let counts = reconcile_path_only(&mut library);
    assert_eq!((counts.reused_hashes, counts.queued_hashes), (2, 0));
    assert_eq!(library.database.counts().unwrap().unique_images, 2);
}

//! Source add, reconciliation, and hashing through the real job runner.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mochi_app::monitor::{OfflineReason, SourceAvailability, SourceMonitor};
use mochi_app::{
    AddSourceError, FolderMatch, IndexingConcurrency, RelocateSourceError, SourceService,
    indexing_runner,
};
use mochi_core::{JobKind, JobState};
use mochi_db::{Database, DatabaseWriter, LibraryCounts, SourceRemovalMode, WriterThread};
use mochi_jobs::{RunnerConfig, RunnerControl, ShutdownTrigger, SystemClock, shutdown_channel};
use mochi_platform::NativeFileIdentityProvider;
use tokio::task::JoinHandle;

struct App {
    directory: tempfile::TempDir,
    writer: DatabaseWriter,
    sources: SourceService,
    control: RunnerControl,
    shutdown: ShutdownTrigger,
    runner: JoinHandle<()>,
    thread: WriterThread,
}

impl App {
    fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("photos")).unwrap();
        Self::open(directory)
    }

    /// Start the application over an existing data directory.
    fn open(directory: tempfile::TempDir) -> Self {
        let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let (writer, thread) = DatabaseWriter::spawn(database).unwrap();
        let config = RunnerConfig {
            lease_seconds: 60,
            heartbeat: Duration::from_millis(50),
            idle_poll: Duration::from_millis(20),
            recovery_interval: Duration::from_secs(1),
        };
        let (runner, sources) = indexing_runner(
            writer.clone(),
            config,
            Arc::new(SystemClock),
            IndexingConcurrency::default(),
        )
        .unwrap();
        let control = runner.control();
        let (shutdown, signal) = shutdown_channel();
        let runner = tokio::spawn(runner.run(signal));
        Self {
            directory,
            writer,
            sources,
            control,
            shutdown,
            runner,
            thread,
        }
    }

    fn root(&self) -> PathBuf {
        self.directory.path().join("photos")
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.root().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    async fn wait_until_done(&self, job: uuid::Uuid) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let state = self
                .writer
                .call(move |db| db.job_state(job))
                .await
                .unwrap()
                .unwrap();
            if state == Some(JobState::Completed) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "job stuck at {state:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn counts(&self) -> LibraryCounts {
        self.writer.call(|db| db.counts()).await.unwrap().unwrap()
    }

    /// Wait until the library reaches `expected`, as the UI would by polling.
    async fn wait_for(&self, expected: LibraryCounts) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let counts = self.counts().await;
            if counts == expected {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "library stuck at {counts:?}, expected {expected:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn hash_jobs(&self) -> u64 {
        self.writer
            .call(|db| db.count_jobs(JobKind::FullFileHashing))
            .await
            .unwrap()
            .unwrap()
    }

    /// Stop the runner and the writer, returning the data directory.
    async fn stop(self) -> tempfile::TempDir {
        self.shutdown.shutdown();
        self.runner.await.unwrap();
        drop((self.sources, self.control, self.writer));
        tokio::task::spawn_blocking(move || self.thread.join())
            .await
            .unwrap();
        self.directory
    }
}

fn counts(unique: u64, copies: u64, offline: u64) -> LibraryCounts {
    LibraryCounts {
        unique_images: unique,
        file_copies: copies,
        duplicate_copies: copies - unique,
        offline_images: offline,
        processed_images: 0,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_source_stays_removed_after_scan() {
    let app = App::start();
    app.write("a.cr3", b"raw bytes");
    let added = app.sources.add_source(&app.root()).await.unwrap();
    app.wait_until_done(added.scan_job).await;
    app.wait_for(counts(1, 1, 0)).await;
    let removed = app
        .sources
        .remove_source(added.id, SourceRemovalMode::KeepOrphans)
        .await
        .unwrap();
    assert_eq!((removed.removed_locations, removed.orphaned_images), (1, 1));
    assert!(
        app.writer
            .call(move |db| db.source(added.id))
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    assert_eq!(app.counts().await, counts(0, 0, 0));
    assert!(app.sources.rescan(added.id).await.is_err());
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn added_source_is_scanned_hashed_and_deduplicated() {
    let app = App::start();
    app.write("2026/a.CR3", b"same raw bytes");
    app.write("copies/a-copy.cr3", b"same raw bytes");
    app.write("b.nef", b"different raw bytes");
    app.write("notes.txt", b"not a raw file");

    let added = app.sources.add_source(&app.root()).await.unwrap();
    assert!(added.created);
    app.wait_for(counts(2, 3, 0)).await;

    // Adding the same folder again, spelled differently, only rescans it.
    let again = app
        .sources
        .add_source(&app.root().join("2026").join(".."))
        .await
        .unwrap();
    assert_eq!(again.id, added.id);
    assert!(!again.created);

    // A rename keeps the logical image; the old path is reconciled away.
    fs::rename(app.root().join("b.nef"), app.root().join("b-renamed.nef")).unwrap();
    let rescan = app.sources.rescan(added.id).await.unwrap();
    app.wait_until_done(rescan).await;
    // A rename must not create a second image or leave the old path retained.
    app.wait_for(counts(2, 3, 0)).await;

    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_source_waits_until_resumed_while_others_index() {
    let app = App::start();
    app.write("a.cr3", b"paused raw bytes");
    fs::create_dir(app.directory.path().join("other")).unwrap();
    fs::write(app.directory.path().join("other/b.cr3"), b"other raw bytes").unwrap();
    let root = fs::canonicalize(app.root()).unwrap();
    let paused = app
        .writer
        .call(move |db| {
            db.add_source(
                &mochi_platform::path_key(&root),
                &mochi_platform::display_path(&root),
            )
        })
        .await
        .unwrap()
        .unwrap();
    app.sources
        .set_indexing_paused(paused, true, &app.control)
        .await
        .unwrap();
    let scan = app.sources.rescan(paused).await.unwrap();
    let other = app
        .sources
        .add_source(&app.directory.path().join("other"))
        .await
        .unwrap();
    app.wait_until_done(other.scan_job).await;
    app.wait_for(counts(1, 1, 0)).await;
    let state = app.writer.call(move |db| db.job_state(scan)).await.unwrap();
    assert_eq!(state.unwrap(), Some(JobState::Queued));

    app.sources
        .set_indexing_paused(paused, false, &app.control)
        .await
        .unwrap();
    app.wait_until_done(scan).await;
    app.wait_for(counts(2, 2, 0)).await;
    assert!(
        app.sources
            .set_indexing_paused(uuid::Uuid::new_v4(), true, &app.control)
            .await
            .is_err()
    );
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_and_invalid_roots_are_rejected() {
    let app = App::start();
    app.write("nested/a.cr3", b"a");
    let added = app.sources.add_source(&app.root()).await.unwrap();

    for overlapping in [
        app.root().join("nested"),
        app.directory.path().to_path_buf(),
    ] {
        match app.sources.add_source(&overlapping).await {
            Err(AddSourceError::Overlaps { existing }) => assert_eq!(existing, added.id),
            other => panic!("expected an overlap, got {other:?}"),
        }
    }
    assert!(matches!(
        app.sources
            .add_source(&app.root().join("nested/a.cr3"))
            .await,
        Err(AddSourceError::NotADirectory)
    ));
    assert!(matches!(
        app.sources
            .add_source(Path::new("/definitely/not/here"))
            .await,
        Err(AddSourceError::Unavailable(_))
    ));
    let sources = app
        .writer
        .call(|db| db.list_sources())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sources.len(), 1);
    app.wait_for(counts(1, 1, 0)).await;

    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn completed_hashes_survive_restart_without_rehashing() {
    let app = App::start();
    app.write("a.arw", b"first");
    app.write("b.arw", b"second");
    let added = app.sources.add_source(&app.root()).await.unwrap();
    app.wait_for(counts(2, 2, 0)).await;
    let hashed = app.hash_jobs().await;
    assert_eq!(hashed, 2);
    let trusted = NativeFileIdentityProvider::for_source_root(&app.root())
        .is_ok_and(|identity| identity.is_trusted());

    let app = App::open(app.stop().await);
    let rescan = app.sources.rescan(added.id).await.unwrap();
    app.wait_until_done(rescan).await;
    app.wait_for(counts(2, 2, 0)).await;
    if trusted {
        // Verified fingerprints are reused; nothing is read again.
        assert_eq!(app.hash_jobs().await, hashed);
    }
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnected_source_keeps_assets_and_reconnects_without_duplicate_work() {
    let app = App::start();
    let second_root = app.directory.path().join("other-photos");
    fs::create_dir(&second_root).unwrap();
    app.write("shared.cr3", b"shared raw bytes");
    app.write("only-here.nef", b"unique raw bytes");
    fs::write(second_root.join("copy.cr3"), b"shared raw bytes").unwrap();

    let source = app.sources.add_source(&app.root()).await.unwrap();
    app.sources.add_source(&second_root).await.unwrap();
    app.wait_for(counts(2, 3, 0)).await;
    let hashed = app.hash_jobs().await;
    let trusted = NativeFileIdentityProvider::for_source_root(&app.root())
        .is_ok_and(|identity| identity.is_trusted());

    let disconnected_root = app.directory.path().join("disconnected-photos");
    fs::rename(app.root(), &disconnected_root).unwrap();
    let scan = app.sources.rescan(source.id).await.unwrap();
    app.wait_until_done(scan).await;
    app.wait_for(counts(2, 3, 1)).await;
    assert!(
        !app.writer
            .call(move |db| db.source(source.id))
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .online
    );
    assert_eq!(app.hash_jobs().await, hashed);

    let still_offline = app.sources.rescan(source.id).await.unwrap();
    assert_ne!(
        still_offline, scan,
        "an offline scan must allow a later retry"
    );
    app.wait_until_done(still_offline).await;

    fs::rename(&disconnected_root, app.root()).unwrap();
    let scan = app.sources.rescan(source.id).await.unwrap();
    assert_ne!(scan, still_offline, "reconnection needs a fresh scan");
    app.wait_until_done(scan).await;
    app.wait_for(counts(2, 3, 0)).await;
    assert!(
        app.writer
            .call(move |db| db.source(source.id))
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .online
    );
    if trusted {
        assert_eq!(app.hash_jobs().await, hashed);
    }
    assert_eq!(
        fs::read(app.root().join("shared.cr3")).unwrap(),
        b"shared raw bytes"
    );
    assert_eq!(
        fs::read(second_root.join("copy.cr3")).unwrap(),
        b"shared raw bytes"
    );

    // A complete scan after reconnection removes a genuinely deleted copy.
    fs::remove_file(app.root().join("only-here.nef")).unwrap();
    let scan = app.sources.rescan(source.id).await.unwrap();
    app.wait_until_done(scan).await;
    app.wait_for(counts(1, 2, 0)).await;
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn moved_source_goes_offline_and_relocates_without_rehashing() {
    let app = App::start();
    app.write("a.cr3", b"first raw bytes");
    app.write("nested/b.nef", b"second raw bytes");
    let other_root = app.directory.path().join("other-photos");
    fs::create_dir(&other_root).unwrap();
    let source = app.sources.add_source(&app.root()).await.unwrap();
    app.sources.add_source(&other_root).await.unwrap();
    app.wait_for(counts(2, 2, 0)).await;
    let hashed = app.hash_jobs().await;
    let trusted = NativeFileIdentityProvider::for_source_root(&app.root())
        .is_ok_and(|identity| identity.is_trusted());
    let availability = SourceAvailability::default();
    let monitor = SourceMonitor::new(
        app.writer.clone(),
        app.sources.clone(),
        app.control.clone(),
        availability.clone(),
    );
    assert!(!monitor.check().await, "reachable folders stay as they are");

    // The folder disappears, as when its disk is unplugged.
    let moved = app.directory.path().join("moved-photos");
    fs::rename(app.root(), &moved).unwrap();
    assert!(monitor.check().await);
    app.wait_for(counts(2, 2, 2)).await;
    let record = app
        .writer
        .call(move |db| db.source(source.id))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!record.online);
    let status = availability.status(source.id).unwrap();
    assert_eq!(status.candidate, None);
    assert_ne!(
        status.reason,
        OfflineReason::DiskNotConnected,
        "the volume is still mounted"
    );
    assert!(
        !monitor.check().await,
        "an unchanged offline folder is not reported again"
    );

    // A folder without the source's files, or inside another source, is refused.
    let empty = app.directory.path().join("empty");
    fs::create_dir(&empty).unwrap();
    assert!(matches!(
        app.sources.relocate(source.id, &empty, false).await,
        Err(RelocateSourceError::NoMatchingFiles { sampled: 2 })
    ));
    assert!(matches!(
        app.sources.relocate(source.id, &other_root, true).await,
        Err(RelocateSourceError::Overlaps { .. })
    ));

    let found = app
        .sources
        .relocate(source.id, &moved, false)
        .await
        .unwrap();
    assert_eq!(
        found,
        FolderMatch {
            matched: 2,
            sampled: 2
        }
    );
    app.wait_for(counts(2, 2, 0)).await;
    let record = app
        .writer
        .call(move |db| db.source(source.id))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(record.online);
    assert!(record.display_path.ends_with("moved-photos"));
    if trusted {
        // Verified fingerprints survive the move; nothing is read again.
        assert_eq!(app.hash_jobs().await, hashed);
    }
    monitor.check().await;
    assert_eq!(availability.status(source.id), None);
    // The monitor holds a writer handle; the writer stops once all are gone.
    drop(monitor);
    app.stop().await;
}

//! Watches library source roots so a disconnected disk is noticed without a
//! scan, and a disk that returns under another drive letter can be offered
//! for re-attachment (implementation plan §3.2, ADR 0015).
//!
//! SQLite stays authoritative for availability. The reasons and re-attach
//! candidates kept here are a projection rebuilt on every pass.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mochi_core::JobKind;
use mochi_db::{DatabaseWriter, SourceRecord};
use mochi_jobs::RunnerControl;
use mochi_platform::{CaseSensitivity, VolumeIdentity, is_within, mounted_volumes, path_from_key};
use uuid::Uuid;

use crate::SourceService;
use crate::sources::{FolderMatch, match_folder};

/// How often source roots are checked while the application runs.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(5);
/// A root that does not answer within this time, such as a hung network
/// share, is left in its current state until a later pass.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Why an offline source cannot be reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OfflineReason {
    /// The disk holding the folder is not connected.
    DiskNotConnected,
    /// The disk is connected but the folder is not on it.
    FolderMissing,
}

/// What is known about an offline source beyond its stored availability.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfflineStatus {
    pub reason: OfflineReason,
    /// The same folder found on its disk under another drive letter or mount
    /// point, verified against a sample of its files.
    pub candidate: Option<PathBuf>,
}

/// Offline reasons and re-attach candidates by source.
#[derive(Clone, Debug, Default)]
pub struct SourceAvailability(Arc<Mutex<HashMap<Uuid, OfflineStatus>>>);

impl SourceAvailability {
    #[must_use]
    pub fn status(&self, source_id: Uuid) -> Option<OfflineStatus> {
        self.0.lock().unwrap().get(&source_id).cloned()
    }

    fn replace(&self, statuses: HashMap<Uuid, OfflineStatus>) -> bool {
        let mut current = self.0.lock().unwrap();
        let changed = *current != statuses;
        *current = statuses;
        changed
    }
}

/// What one pass decides for a source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Step {
    /// The root answered as it is recorded; nothing to do.
    Unchanged,
    /// An online root is gone: mark the source offline.
    Disconnect,
    /// An offline root is back at its recorded path: rescan it.
    Reconnect,
    /// The root is still unreachable. `candidate` is where the folder would
    /// be if its volume is mounted elsewhere, still to be verified.
    Offline {
        reason: OfflineReason,
        candidate: Option<PathBuf>,
    },
}

/// Decide a source's step from whether its root is present and which
/// volumes are mounted. Pure, so every transition is unit-tested.
#[must_use]
pub fn step(source: &SourceRecord, root: &Path, present: bool, volumes: &[VolumeIdentity]) -> Step {
    match (source.online, present) {
        (true, true) => Step::Unchanged,
        (true, false) => Step::Disconnect,
        (false, true) => Step::Reconnect,
        (false, false) => {
            let case = CaseSensitivity::assumed_for_host();
            let Some(recorded) = &source.volume else {
                // Without a recorded volume, a root under no mounted volume
                // means its disk is away.
                let mounted = volumes
                    .iter()
                    .any(|volume| is_within(root, &volume.mount_point, case));
                return Step::Offline {
                    reason: if mounted {
                        OfflineReason::FolderMissing
                    } else {
                        OfflineReason::DiskNotConnected
                    },
                    candidate: None,
                };
            };
            let Some(volume) = volumes.iter().find(|volume| volume.id == recorded.id) else {
                return Step::Offline {
                    reason: OfflineReason::DiskNotConnected,
                    candidate: None,
                };
            };
            let candidate = path_from_key(&recorded.relative_key)
                .ok()
                .map(|relative| volume.mount_point.join(relative))
                .filter(|candidate| !same_path(candidate, root, case));
            Step::Offline {
                reason: if candidate.is_some() {
                    OfflineReason::DiskNotConnected
                } else {
                    OfflineReason::FolderMissing
                },
                candidate,
            }
        }
    }
}

fn same_path(first: &Path, second: &Path, case: CaseSensitivity) -> bool {
    is_within(first, second, case) && is_within(second, first, case)
}

/// Checks every source root on an interval.
#[derive(Clone)]
pub struct SourceMonitor {
    writer: DatabaseWriter,
    sources: SourceService,
    control: RunnerControl,
    availability: SourceAvailability,
    /// Roots whose check has not answered yet; they are not checked again
    /// until it does, so a hung share cannot pile up blocked threads.
    in_flight: Arc<Mutex<HashSet<Uuid>>>,
}

impl SourceMonitor {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        sources: SourceService,
        control: RunnerControl,
        availability: SourceAvailability,
    ) -> Self {
        Self {
            writer,
            sources,
            control,
            availability,
            in_flight: Arc::default(),
        }
    }

    /// Check every source once. Returns whether anything the interface
    /// shows changed.
    pub async fn check(&self) -> bool {
        let Ok(Ok(sources)) = self.writer.call(|db| db.list_sources()).await else {
            return false;
        };
        let volumes = tokio::task::spawn_blocking(mounted_volumes)
            .await
            .unwrap_or_default();
        let mut changed = false;
        let mut statuses = HashMap::new();
        for source in sources {
            let Ok(root) = path_from_key(&source.path_key) else {
                continue;
            };
            let Some(present) = self.root_present(source.id, &root).await else {
                // No answer yet: keep what is known.
                if let Some(status) = self.availability.status(source.id) {
                    statuses.insert(source.id, status);
                }
                continue;
            };
            let mut next = step(&source, &root, present, &volumes);
            if next == Step::Disconnect {
                changed |= self.disconnect(source.id).await;
                let offline = SourceRecord {
                    online: false,
                    ..source.clone()
                };
                next = step(&offline, &root, present, &volumes);
            }
            match next {
                Step::Unchanged | Step::Disconnect => {}
                Step::Reconnect => {
                    tracing::info!(source_id = %source.id, "source reconnected");
                    if self.sources.rescan(source.id).await.is_err() {
                        tracing::warn!(source_id = %source.id, "could not rescan a reconnected source");
                    }
                }
                Step::Offline { reason, candidate } => {
                    let candidate = match candidate {
                        Some(candidate) => self.verify(source.id, candidate).await,
                        None => None,
                    };
                    statuses.insert(source.id, OfflineStatus { reason, candidate });
                }
            }
        }
        changed | self.availability.replace(statuses)
    }

    /// Check on [`CHECK_INTERVAL`] until the application exits, calling
    /// `on_change` when availability changes.
    pub async fn run(self, on_change: impl Fn() + Send + 'static) {
        loop {
            if self.check().await {
                on_change();
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    }

    /// Whether `root` is a folder, or `None` if its check is still running.
    async fn root_present(&self, source_id: Uuid, root: &Path) -> Option<bool> {
        if !self.in_flight.lock().unwrap().insert(source_id) {
            return None;
        }
        let in_flight = self.in_flight.clone();
        let root = root.to_path_buf();
        let check = tokio::task::spawn_blocking(move || {
            let present = root.is_dir();
            in_flight.lock().unwrap().remove(&source_id);
            present
        });
        match tokio::time::timeout(CHECK_TIMEOUT, check).await {
            Ok(Ok(present)) => Some(present),
            _ => None,
        }
    }

    async fn disconnect(&self, source_id: Uuid) -> bool {
        tracing::info!(%source_id, "source disconnected");
        match self
            .writer
            .call(move |db| db.mark_source_unreachable(source_id))
            .await
        {
            Ok(Ok(was_online)) => {
                // Running hashes return to the queue, where they wait for
                // the folder instead of failing on it.
                self.control
                    .interrupt_matching(JobKind::FullFileHashing, |payload| {
                        payload_source(payload) == Some(source_id)
                    });
                was_online
            }
            _ => {
                tracing::warn!(%source_id, "could not mark a source offline");
                false
            }
        }
    }

    /// `candidate` if it holds the source's files.
    async fn verify(&self, source_id: Uuid, candidate: PathBuf) -> Option<PathBuf> {
        let samples = self
            .writer
            .call(move |db| db.sample_locations(source_id, FolderMatch::SAMPLE))
            .await
            .ok()?
            .ok()?;
        tokio::task::spawn_blocking(move || {
            (candidate.is_dir() && match_folder(&candidate, &samples).is_convincing())
                .then_some(candidate)
        })
        .await
        .ok()
        .flatten()
    }
}

fn payload_source(payload_json: &str) -> Option<Uuid> {
    let payload: serde_json::Value = serde_json::from_str(payload_json).ok()?;
    Uuid::parse_str(payload.get("source_id")?.as_str()?).ok()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use mochi_db::{SourceRecord, SourceVolume};
    use mochi_platform::{VolumeIdentity, path_key};
    use uuid::Uuid;

    use super::{OfflineReason, Step, step};

    fn source(online: bool, volume: Option<(&str, &str)>) -> SourceRecord {
        SourceRecord {
            id: Uuid::new_v4(),
            path_key: path_key(Path::new("/media/old/photos")),
            display_path: "/media/old/photos".to_owned(),
            online,
            volume: volume.map(|(id, relative)| SourceVolume {
                id: id.to_owned(),
                label: None,
                relative_key: path_key(Path::new(relative)),
            }),
        }
    }

    fn mounted(id: &str, mount: &str) -> VolumeIdentity {
        VolumeIdentity {
            id: id.to_owned(),
            label: None,
            mount_point: PathBuf::from(mount),
        }
    }

    const ROOT: &str = "/media/old/photos";

    #[test]
    fn online_sources_disconnect_when_their_root_goes() {
        let online = source(true, None);
        assert_eq!(step(&online, Path::new(ROOT), true, &[]), Step::Unchanged);
        assert_eq!(step(&online, Path::new(ROOT), false, &[]), Step::Disconnect);
    }

    #[test]
    fn offline_sources_reconnect_at_their_recorded_path() {
        let offline = source(false, Some(("uuid:a", "photos")));
        assert_eq!(step(&offline, Path::new(ROOT), true, &[]), Step::Reconnect);
    }

    #[test]
    fn a_volume_under_a_new_mount_offers_the_folder_there() {
        let offline = source(false, Some(("uuid:a", "photos")));
        let volumes = [mounted("uuid:root", "/"), mounted("uuid:a", "/media/new")];
        assert_eq!(
            step(&offline, Path::new(ROOT), false, &volumes),
            Step::Offline {
                reason: OfflineReason::DiskNotConnected,
                candidate: Some(PathBuf::from("/media/new/photos")),
            }
        );
    }

    #[test]
    fn an_absent_volume_means_the_disk_is_not_connected() {
        let offline = source(false, Some(("uuid:a", "photos")));
        let volumes = [mounted("uuid:root", "/")];
        assert_eq!(
            step(&offline, Path::new(ROOT), false, &volumes),
            Step::Offline {
                reason: OfflineReason::DiskNotConnected,
                candidate: None,
            }
        );
    }

    #[test]
    fn a_volume_at_its_old_mount_without_the_folder_means_it_moved() {
        let offline = source(false, Some(("uuid:a", "photos")));
        let volumes = [mounted("uuid:a", "/media/old")];
        assert_eq!(
            step(&offline, Path::new(ROOT), false, &volumes),
            Step::Offline {
                reason: OfflineReason::FolderMissing,
                candidate: None,
            }
        );
    }

    #[test]
    fn without_a_recorded_volume_mounts_decide_the_reason() {
        let offline = source(false, None);
        assert_eq!(
            step(
                &offline,
                Path::new(ROOT),
                false,
                &[mounted("uuid:b", "/home")]
            ),
            Step::Offline {
                reason: OfflineReason::DiskNotConnected,
                candidate: None,
            }
        );
        assert_eq!(
            step(
                &offline,
                Path::new(ROOT),
                false,
                &[mounted("uuid:root", "/")]
            ),
            Step::Offline {
                reason: OfflineReason::FolderMissing,
                candidate: None,
            }
        );
    }
}

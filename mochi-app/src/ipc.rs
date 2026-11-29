//! Narrow, typed IPC between the Rust core and the React interface (plan §2.4).
//!
//! These DTOs are the only shapes the frontend sees. TypeScript definitions
//! are generated from them into `ui/src/bindings` by `cargo test`; CI checks
//! that the committed bindings are current.

use mochi_core::JobState;
use mochi_core::annotations::TagOrigin;
use mochi_core::preview::{PreviewErrorKind, PreviewOrigin, RawMetadata};
use mochi_core::theme::{
    AccentPalette, DARK_BACKGROUNDS, LIGHT_BACKGROUNDS, ThemeAccent, pick_accent,
};
use mochi_db::{
    AssetAvailability, AssetCursor, AssetDetail, AssetPage, Dashboard, FacetCounts, FacetValue,
    GroupDetail, GroupSummary, IndexingProgress, LibraryAsset, LocationAvailability, PreviewRecord,
    PreviewState, QueueDepth, SourceSummary,
};
use mochi_indexer::Throughput;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::monitor::{OfflineReason, OfflineStatus};

macro_rules! dto {
    ($item:item) => {
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
        #[serde(rename_all = "camelCase")]
        #[ts(export, export_to = "../../ui/src/bindings/")]
        $item
    };
}

dto! {
    pub struct QueueDto {
        #[ts(type = "number")]
        pub queued: u64,
        #[ts(type = "number")]
        pub running: u64,
        #[ts(type = "number")]
        pub failed: u64,
    }
}

dto! {
    /// Scanning and hashing of the current scan generation. `total` keeps
    /// growing while `scanning` is true.
    pub struct IndexingProgressDto {
        /// Files hashed out of `total`.
        #[ts(type = "number")]
        pub hashed: u64,
        #[ts(type = "number")]
        pub total: u64,
        /// Files whose hashing failed; they count toward `total`.
        #[ts(type = "number")]
        pub failed: u64,
        pub scanning: bool,
        /// Folders with work left whose indexing is paused.
        #[ts(type = "number")]
        pub paused: u64,
        /// Data left to hash, estimated when some files were queued before
        /// sizes were recorded; `null` when no size is known.
        #[ts(type = "number | null")]
        pub remaining_bytes: Option<u64>,
    }
}

dto! {
    /// Recent hashing speed, present only while hashing is moving.
    pub struct HashingSpeedDto {
        #[ts(type = "number")]
        pub bytes_per_second: u64,
        pub files_per_second: f64,
        /// Estimated time to hash the files left; `null` when unknown.
        #[ts(type = "number | null")]
        pub seconds_left: Option<u64>,
    }
}

dto! {
    pub struct DashboardDto {
        #[ts(type = "number")]
        pub unique_images: u64,
        /// Unique images in the Processed section; part of `unique_images`.
        #[ts(type = "number")]
        pub processed_images: u64,
        #[ts(type = "number")]
        pub file_copies: u64,
        #[ts(type = "number")]
        pub duplicate_copies: u64,
        #[ts(type = "number")]
        pub offline_images: u64,
        #[ts(type = "number")]
        pub orphaned_images: u64,
        #[ts(type = "number")]
        pub sources: u64,
        /// Folders that cannot be reached, such as on an unplugged disk.
        #[ts(type = "number")]
        pub offline_sources: u64,
        #[ts(type = "number")]
        pub previews_ready: u64,
        #[ts(type = "number")]
        pub previews_failed: u64,
        pub scans: QueueDto,
        pub hashing: QueueDto,
        pub previews: QueueDto,
        /// WebP conversions of older JPEG previews.
        pub conversions: QueueDto,
        /// Scanning and hashing summed over unpaused folders with work left;
        /// `paused` counts the paused ones.
        pub indexing: IndexingProgressDto,
        /// Every folder's speed summed; time left is the slowest folder's,
        /// since folders on different disks hash in parallel.
        pub hashing_speed: Option<HashingSpeedDto>,
        /// Unpaused folders with indexing work left.
        pub hashing_folders: Vec<FolderHashingDto>,
        pub analysis: AnalysisStatusDto,
    }
}

dto! {
    pub struct FolderHashingDto {
        pub source_id: String,
        pub display_path: String,
        /// Label of the disk holding the folder, when known.
        pub volume_label: Option<String>,
        pub indexing: IndexingProgressDto,
        /// `null` until the folder has hashed long enough to measure.
        pub speed: Option<HashingSpeedDto>,
    }
}

dto! {
    pub struct SourceDto {
        pub id: String,
        pub display_path: String,
        pub online: bool,
        #[ts(type = "number")]
        pub file_copies: u64,
        /// False until the first scan finishes.
        pub scanned: bool,
        pub indexing_paused: bool,
        pub indexing: IndexingProgressDto,
        /// Why an offline folder cannot be reached, once it has been checked.
        pub offline_reason: Option<OfflineReasonDto>,
        /// Label of the disk holding the folder, when known.
        pub volume_label: Option<String>,
        /// Where the folder was found after its disk returned under another
        /// drive letter; re-attaching points the folder there.
        pub reattach_candidate: Option<String>,
    }
}

dto! {
    pub enum OfflineReasonDto {
        DiskNotConnected,
        FolderMissing,
    }
}

dto! {
    /// Result of re-attaching or locating a folder.
    #[serde(tag = "kind")]
    pub enum RelocateOutcomeDto {
        /// The folder now points at the new location and is being rescanned.
        Relocated {
            matched: u32,
            sampled: u32,
        },
        /// The chosen folder holds none of the sampled files; confirming
        /// points the folder there anyway.
        #[serde(rename_all = "camelCase")]
        NeedsConfirmation {
            display_path: String,
            sampled: u32,
        },
        /// The folder picker was closed.
        Cancelled,
    }
}

dto! {
    pub struct AddedSourceDto {
        pub id: String,
        /// False when the folder was already a source; it was rescanned.
        pub created: bool,
    }
}

dto! {
    pub struct SourceRemovalImpactDto {
        #[ts(type = "number")]
        pub file_copies: u64,
        #[ts(type = "number")]
        pub images_only_here: u64,
        #[ts(type = "number")]
        pub images_also_elsewhere: u64,
        #[ts(type = "number")]
        pub analyzed_only_here: u64,
        #[ts(type = "number")]
        pub in_groups_only_here: u64,
        #[ts(type = "number")]
        pub edited_only_here: u64,
    }
}

dto! {
    pub struct RemovedSourceDto {
        #[ts(type = "number")]
        pub removed_locations: u64,
        #[ts(type = "number")]
        pub orphaned_images: u64,
        #[ts(type = "number")]
        pub deleted_images: u64,
    }
}

dto! {
    pub enum PreviewStateDto {
        Pending,
        Ready,
        Failed,
    }
}

dto! {
    pub struct AssetTileDto {
        pub id: String,
        /// File name of one retained copy.
        pub name: String,
        pub display_path: String,
        #[ts(type = "number")]
        pub file_copies: u64,
        pub online: bool,
        pub preview: PreviewStateDto,
        pub orphaned: bool,
    }
}

dto! {
    pub struct CursorDto {
        pub discovered_at: String,
        /// Capture-time position, used by the Processed section (ADR 0034).
        #[ts(type = "number")]
        pub taken_at: i64,
        pub asset_id: String,
    }
}

dto! {
    /// A library section: RAW and DNG files, or processed images such as
    /// TIFF exports (ADR 0034).
    #[derive(Copy, Eq)]
    pub enum MediaKindDto {
        Raw,
        Processed,
    }
}

impl From<MediaKindDto> for mochi_core::MediaKind {
    fn from(kind: MediaKindDto) -> Self {
        match kind {
            MediaKindDto::Raw => Self::Raw,
            MediaKindDto::Processed => Self::Processed,
        }
    }
}

dto! {
    pub struct AssetPageDto {
        pub assets: Vec<AssetTileDto>,
        pub next: Option<CursorDto>,
        /// Every matching image; set on the first page only.
        #[ts(type = "number | null")]
        pub total: Option<u64>,
    }
}

dto! {
    pub enum AvailabilityDto {
        Online,
        Offline,
        Missing,
    }
}

dto! {
    pub struct LocationDto {
        pub source_path: String,
        pub relative_path: String,
        #[ts(type = "number")]
        pub byte_length: u64,
        pub availability: AvailabilityDto,
    }
}

dto! {
    pub struct PreviewDto {
        pub ready: bool,
        /// `embedded` or `halfSizeDemosaic` when ready.
        pub origin: Option<String>,
        pub width: Option<u32>,
        pub height: Option<u32>,
        /// Failure kind and a path-free message when not ready.
        pub error_kind: Option<String>,
        pub error_message: Option<String>,
    }
}

dto! {
    pub struct MetadataDto {
        pub make: Option<String>,
        pub model: Option<String>,
        pub lens: Option<String>,
        /// Camera clock, seconds since the Unix epoch, time zone unknown.
        #[ts(type = "number | null")]
        pub captured_at: Option<i64>,
        pub iso: Option<f32>,
        pub shutter_seconds: Option<f32>,
        pub aperture: Option<f32>,
        pub focal_length_mm: Option<f32>,
        pub raw_width: u32,
        pub raw_height: u32,
    }
}

dto! {
    pub struct AssetDetailDto {
        pub id: String,
        pub content_hash: String,
        #[ts(type = "number")]
        pub byte_length: u64,
        pub discovered_at: String,
        pub locations: Vec<LocationDto>,
        pub orphaned: bool,
        pub display_path: String,
        pub preview: Option<PreviewDto>,
        pub metadata: Option<MetadataDto>,
        /// Effective description after user edits; `null` until analyzed.
        pub description: Option<String>,
        pub description_edited: bool,
        pub tags: Vec<AssetTagDto>,
        pub categories: Vec<String>,
    }
}

dto! {
    /// The operating-system accent for each theme; `null` keeps the built-in
    /// accent (no readable shade, or the platform exposes none).
    pub struct SystemAccentDto {
        pub light: Option<ThemeAccentDto>,
        pub dark: Option<ThemeAccentDto>,
    }
}

dto! {
    pub struct ThemeAccentDto {
        /// `#rrggbb`.
        pub accent: String,
        /// Text color drawn on the accent, `#rrggbb`.
        pub contrast_text: String,
    }
}

impl From<ThemeAccent> for ThemeAccentDto {
    fn from(accent: ThemeAccent) -> Self {
        Self {
            accent: accent.accent.to_hex(),
            contrast_text: accent.contrast_text.to_hex(),
        }
    }
}

impl SystemAccentDto {
    #[must_use]
    pub fn from_palette(palette: Option<&AccentPalette>) -> Self {
        let pick = |backgrounds: &[_]| {
            palette
                .and_then(|palette| pick_accent(palette, backgrounds))
                .map(Into::into)
        };
        Self {
            light: pick(&LIGHT_BACKGROUNDS),
            dark: pick(&DARK_BACKGROUNDS),
        }
    }
}

dto! {
    pub enum TagOriginDto {
        Ai,
        User,
        Lightroom,
    }
}

dto! {
    /// One visible tag and every layer that contributes it.
    pub struct AssetTagDto {
        pub display: String,
        pub origins: Vec<TagOriginDto>,
    }
}

impl From<TagOrigin> for TagOriginDto {
    fn from(origin: TagOrigin) -> Self {
        match origin {
            TagOrigin::Ai => Self::Ai,
            TagOrigin::User => Self::User,
            TagOrigin::Lightroom => Self::Lightroom,
        }
    }
}

impl From<QueueDepth> for QueueDto {
    fn from(queue: QueueDepth) -> Self {
        Self {
            queued: queue.queued,
            running: queue.running,
            failed: queue.failed,
        }
    }
}

impl From<IndexingProgress> for IndexingProgressDto {
    fn from(progress: IndexingProgress) -> Self {
        Self {
            hashed: progress.hashed,
            total: progress.total(),
            failed: progress.failed,
            scanning: progress.scanning,
            paused: progress.paused,
            remaining_bytes: remaining_bytes(&progress),
        }
    }
}

/// Bytes left to hash. Files queued before sizes were recorded count as
/// the average of the sized ones.
fn remaining_bytes(progress: &IndexingProgress) -> Option<u64> {
    if progress.pending == 0 {
        return Some(0);
    }
    if progress.pending_sized == 0 {
        return None;
    }
    let unsized_files = progress.pending.saturating_sub(progress.pending_sized);
    let average = progress.pending_bytes / progress.pending_sized;
    Some(progress.pending_bytes + unsized_files * average)
}

impl FolderHashingDto {
    /// Folders with hashing or scanning left, with each one's speed.
    #[must_use]
    pub fn active(
        sources: Vec<SourceSummary>,
        speed: impl Fn(uuid::Uuid) -> Option<Throughput>,
    ) -> Vec<Self> {
        sources
            .into_iter()
            .filter(|source| source.indexing.has_work() && source.indexing.paused == 0)
            .map(|source| Self {
                source_id: source.id.to_string(),
                display_path: source.display_path,
                volume_label: source.volume_label,
                speed: speed(source.id).map(|speed| HashingSpeedDto::new(&source.indexing, speed)),
                indexing: source.indexing.into(),
            })
            .collect()
    }
}

impl HashingSpeedDto {
    /// All folders' speeds summed. Folders hash in parallel, so the time
    /// left is the longest of theirs.
    #[must_use]
    pub fn total(folders: &[FolderHashingDto]) -> Option<Self> {
        let speeds: Vec<&Self> = folders
            .iter()
            .filter_map(|folder| folder.speed.as_ref())
            .collect();
        if speeds.is_empty() {
            return None;
        }
        // A folder still measuring has no estimate, so neither has the total.
        let measuring = folders
            .iter()
            .any(|folder| folder.indexing.hashed < folder.indexing.total && folder.speed.is_none());
        Some(Self {
            bytes_per_second: speeds.iter().map(|speed| speed.bytes_per_second).sum(),
            files_per_second: (speeds
                .iter()
                .map(|speed| speed.files_per_second)
                .sum::<f64>()
                * 10.0)
                .round()
                / 10.0,
            seconds_left: if measuring {
                None
            } else {
                speeds
                    .iter()
                    .map(|speed| speed.seconds_left)
                    .max()
                    .flatten()
            },
        })
    }

    /// The speed, with the time left for `progress` at that speed: by data
    /// when sizes are known, otherwise by file count.
    #[must_use]
    pub fn new(progress: &IndexingProgress, speed: Throughput) -> Self {
        let seconds = |left: f64, per_second: f64| {
            (progress.pending > 0 && per_second > 0.0).then(|| (left / per_second).ceil() as u64)
        };
        let seconds_left = match remaining_bytes(progress) {
            Some(bytes) => seconds(bytes as f64, speed.bytes_per_second),
            None => seconds(progress.pending as f64, speed.files_per_second),
        };
        Self {
            bytes_per_second: speed.bytes_per_second.round() as u64,
            files_per_second: (speed.files_per_second * 10.0).round() / 10.0,
            seconds_left,
        }
    }
}

impl DashboardDto {
    #[must_use]
    pub fn new(
        dashboard: Dashboard,
        analysis: AnalysisStatusDto,
        hashing_folders: Vec<FolderHashingDto>,
    ) -> Self {
        let hashing_speed = HashingSpeedDto::total(&hashing_folders);
        Self {
            unique_images: dashboard.counts.unique_images,
            processed_images: dashboard.counts.processed_images,
            file_copies: dashboard.counts.file_copies,
            duplicate_copies: dashboard.counts.duplicate_copies,
            offline_images: dashboard.counts.offline_images,
            orphaned_images: dashboard.orphaned_images,
            sources: dashboard.sources,
            offline_sources: dashboard.offline_sources,
            previews_ready: dashboard.previews_ready,
            previews_failed: dashboard.previews_failed,
            scans: dashboard.scans.into(),
            hashing: dashboard.hashing.into(),
            previews: dashboard.previews.into(),
            conversions: dashboard.conversions.into(),
            indexing: dashboard.indexing.into(),
            hashing_speed,
            hashing_folders,
            analysis,
        }
    }
}

impl SourceDto {
    #[must_use]
    pub fn new(source: SourceSummary, status: Option<OfflineStatus>) -> Self {
        let status = status.filter(|_| !source.online);
        Self {
            offline_reason: status.as_ref().map(|status| match status.reason {
                OfflineReason::DiskNotConnected => OfflineReasonDto::DiskNotConnected,
                OfflineReason::FolderMissing => OfflineReasonDto::FolderMissing,
            }),
            reattach_candidate: status
                .and_then(|status| status.candidate)
                .map(|candidate| mochi_platform::display_path(&candidate)),
            ..source.into()
        }
    }
}

impl From<SourceSummary> for SourceDto {
    fn from(source: SourceSummary) -> Self {
        Self {
            offline_reason: None,
            volume_label: source.volume_label,
            reattach_candidate: None,
            id: source.id.to_string(),
            display_path: source.display_path,
            online: source.online,
            file_copies: source.file_copies,
            scanned: source.scan_generation > 0,
            indexing_paused: source.indexing_paused,
            indexing: source.indexing.into(),
        }
    }
}

pub(crate) fn file_name(display_path: &str) -> String {
    display_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(display_path)
        .to_owned()
}

impl From<LibraryAsset> for AssetTileDto {
    fn from(asset: LibraryAsset) -> Self {
        Self {
            id: asset.asset_id.to_string(),
            name: file_name(&asset.display_path),
            display_path: asset.display_path,
            file_copies: asset.file_copies,
            online: asset.availability == AssetAvailability::Online,
            preview: match asset.preview {
                PreviewState::Pending => PreviewStateDto::Pending,
                PreviewState::Ready => PreviewStateDto::Ready,
                PreviewState::Failed => PreviewStateDto::Failed,
            },
            orphaned: asset.orphaned,
        }
    }
}

impl From<AssetCursor> for CursorDto {
    fn from(cursor: AssetCursor) -> Self {
        Self {
            discovered_at: cursor.discovered_at,
            taken_at: cursor.taken_at,
            asset_id: cursor.asset_id.to_string(),
        }
    }
}

impl From<AssetPage> for AssetPageDto {
    fn from(page: AssetPage) -> Self {
        Self {
            assets: page.assets.into_iter().map(Into::into).collect(),
            next: page.next.map(Into::into),
            total: page.total,
        }
    }
}

const fn origin_name(origin: PreviewOrigin) -> &'static str {
    match origin {
        PreviewOrigin::Embedded => "embedded",
        PreviewOrigin::HalfSizeDemosaic => "halfSizeDemosaic",
        PreviewOrigin::Decoded => "decoded",
    }
}

const fn error_kind_name(kind: PreviewErrorKind) -> &'static str {
    match kind {
        PreviewErrorKind::Unsupported => "unsupported",
        PreviewErrorKind::Corrupt => "corrupt",
        PreviewErrorKind::Io => "io",
        PreviewErrorKind::TooLarge => "tooLarge",
        PreviewErrorKind::InvalidRequest => "invalidRequest",
        PreviewErrorKind::Internal => "internal",
    }
}

impl From<PreviewRecord> for PreviewDto {
    fn from(record: PreviewRecord) -> Self {
        match record {
            PreviewRecord::Ready {
                origin, preview, ..
            } => Self {
                ready: true,
                origin: Some(origin_name(origin).to_owned()),
                width: Some(preview.image.width),
                height: Some(preview.image.height),
                error_kind: None,
                error_message: None,
            },
            PreviewRecord::Failed(failure) => Self {
                ready: false,
                origin: None,
                width: None,
                height: None,
                error_kind: Some(error_kind_name(failure.kind).to_owned()),
                error_message: Some(failure.message),
            },
        }
    }
}

impl From<RawMetadata> for MetadataDto {
    fn from(metadata: RawMetadata) -> Self {
        Self {
            make: metadata.make,
            model: metadata.model,
            lens: metadata.lens,
            captured_at: metadata.captured_at,
            iso: metadata.iso,
            shutter_seconds: metadata.shutter_seconds,
            aperture: metadata.aperture,
            focal_length_mm: metadata.focal_length_mm,
            raw_width: metadata.raw_width,
            raw_height: metadata.raw_height,
        }
    }
}

impl From<AssetDetail> for AssetDetailDto {
    fn from(detail: AssetDetail) -> Self {
        let display_path = detail
            .locations
            .first()
            .map(|location| location.relative_display_path.clone())
            .or(detail.orphan_display_path.clone())
            .unwrap_or_default();
        Self {
            id: detail.asset_id.to_string(),
            content_hash: detail.content_hash,
            byte_length: detail.byte_length,
            discovered_at: detail.discovered_at,
            locations: detail
                .locations
                .into_iter()
                .map(|location| LocationDto {
                    source_path: location.source_display_path,
                    relative_path: location.relative_display_path,
                    byte_length: location.byte_length,
                    availability: match location.availability {
                        LocationAvailability::Online => AvailabilityDto::Online,
                        LocationAvailability::Offline => AvailabilityDto::Offline,
                        LocationAvailability::Missing => AvailabilityDto::Missing,
                    },
                })
                .collect(),
            orphaned: detail.orphaned,
            display_path,
            preview: detail.preview.map(Into::into),
            metadata: detail.metadata.map(Into::into),
            description: detail.annotations.description,
            description_edited: detail.annotations.description_edited,
            tags: detail
                .annotations
                .tags
                .into_iter()
                .map(|tag| AssetTagDto {
                    display: tag.display,
                    origins: tag.origins.into_iter().map(Into::into).collect(),
                })
                .collect(),
            categories: detail.annotations.categories,
        }
    }
}

dto! {
    /// Every active library filter; values OR within a field and AND across
    /// fields (ADR 0008). Missing fields mean "no restriction".
    #[serde(default)]
    #[derive(Default)]
    pub struct LibraryFilterDto {
        /// The library section; every section when absent (groups).
        pub kind: Option<MediaKindDto>,
        pub include_orphaned: bool,
        pub query: Option<String>,
        pub years: Vec<i32>,
        /// `YYYY-MM`, as returned by the month facet.
        pub months: Vec<String>,
        pub camera_models: Vec<String>,
        pub lenses: Vec<String>,
        /// Bucket ids from the ISO facet.
        pub iso: Vec<String>,
        pub apertures: Vec<String>,
        pub focal_lengths: Vec<String>,
        pub keyword_ids: Vec<String>,
        pub categories: Vec<String>,
        pub group_id: Option<String>,
    }
}

dto! {
    pub struct FacetValueDto {
        pub id: String,
        pub label: String,
        #[ts(type = "number")]
        pub count: u64,
    }
}

dto! {
    pub struct LibraryFacetsDto {
        pub years: Vec<FacetValueDto>,
        pub months: Vec<FacetValueDto>,
        pub camera_models: Vec<FacetValueDto>,
        pub lenses: Vec<FacetValueDto>,
        pub iso: Vec<FacetValueDto>,
        pub apertures: Vec<FacetValueDto>,
        pub focal_lengths: Vec<FacetValueDto>,
        pub tags: Vec<FacetValueDto>,
        pub categories: Vec<FacetValueDto>,
        /// The library changed since these counts were computed; fresh
        /// counts follow a `facets-ready` event.
        pub stale: bool,
    }
}

dto! {
    pub struct GroupCursorDto {
        pub name_key: String,
        pub id: String,
    }
}

dto! {
    pub struct GroupSummaryDto {
        pub id: String,
        pub name: String,
        #[ts(type = "number")]
        pub member_count: u64,
        pub cover_asset_id: Option<String>,
        pub manual_tags: Vec<String>,
    }
}

dto! {
    pub struct GroupPageDto {
        pub groups: Vec<GroupSummaryDto>,
        pub next: Option<GroupCursorDto>,
    }
}

dto! {
    /// What the library's duplicates add up to (ADR 0020).
    pub struct DuplicateSummaryDto {
        #[ts(type = "number")]
        pub images: u64,
        /// Copies beyond the first of each image, hard links included.
        #[ts(type = "number")]
        pub extra_copies: u64,
        /// Disk space the extra copies take; hard links take none.
        #[ts(type = "number")]
        pub extra_bytes: u64,
    }
}

dto! {
    pub struct DuplicateLocationDto {
        /// The library folder as the user added it.
        pub source_path: String,
        pub relative_path: String,
        pub availability: AvailabilityDto,
        /// Another listed copy is the same file on disk.
        pub hard_link: bool,
    }
}

dto! {
    pub struct DuplicateImageDto {
        pub asset: AssetTileDto,
        #[ts(type = "number")]
        pub byte_length: u64,
        pub locations: Vec<DuplicateLocationDto>,
    }
}

dto! {
    pub struct DuplicatePageDto {
        pub images: Vec<DuplicateImageDto>,
        pub next: Option<CursorDto>,
        /// Set on the first page only.
        pub summary: Option<DuplicateSummaryDto>,
    }
}

impl From<mochi_db::DuplicatePage> for DuplicatePageDto {
    fn from(page: mochi_db::DuplicatePage) -> Self {
        Self {
            images: page
                .images
                .into_iter()
                .map(|image| DuplicateImageDto {
                    byte_length: image.asset.byte_length,
                    asset: image.asset.into(),
                    locations: image
                        .locations
                        .into_iter()
                        .map(|location| DuplicateLocationDto {
                            source_path: location.source_display_path,
                            relative_path: location.relative_display_path,
                            availability: match location.availability {
                                LocationAvailability::Online => AvailabilityDto::Online,
                                LocationAvailability::Offline => AvailabilityDto::Offline,
                                LocationAvailability::Missing => AvailabilityDto::Missing,
                            },
                            hard_link: location.hard_link,
                        })
                        .collect(),
                })
                .collect(),
            next: page.next.map(Into::into),
            summary: page.summary.map(|summary| DuplicateSummaryDto {
                images: summary.images,
                extra_copies: summary.extra_copies,
                extra_bytes: summary.extra_bytes,
            }),
        }
    }
}

dto! {
    /// A detected interval sequence such as a timelapse (ADR 0019).
    /// Times are camera clock seconds, which rarely carry a time zone.
    pub struct SequenceSummaryDto {
        /// The first frame's image id.
        pub id: String,
        pub camera: Option<String>,
        pub lens: Option<String>,
        pub focal_length_mm: Option<f32>,
        #[ts(type = "number")]
        pub started_at: i64,
        #[ts(type = "number")]
        pub ended_at: i64,
        #[ts(type = "number")]
        pub frame_count: u64,
        pub interval_seconds: f64,
        pub shortest_shutter_seconds: Option<f32>,
        pub longest_shutter_seconds: Option<f32>,
        /// The middle frame, which usually shows the scene best.
        pub cover_asset_id: String,
    }
}

dto! {
    pub struct SequenceDetailDto {
        pub summary: SequenceSummaryDto,
        /// Every frame in capture order.
        pub asset_ids: Vec<String>,
    }
}

dto! {
    /// Images taken on one calendar day in one year (ADR 0038).
    pub struct DayInYearDto {
        pub year: i32,
        /// Every image of that day, in capture order.
        pub asset_ids: Vec<String>,
    }
}

dto! {
    pub struct OnThisDayDto {
        pub month: u32,
        pub day: u32,
        /// Years with images on that day, newest first.
        pub years: Vec<DayInYearDto>,
    }
}

impl From<&mochi_core::sequences::Sequence> for SequenceSummaryDto {
    fn from(sequence: &mochi_core::sequences::Sequence) -> Self {
        Self {
            id: sequence.id.to_string(),
            camera: sequence.camera.clone(),
            lens: sequence.lens.clone(),
            focal_length_mm: sequence.focal_length_mm,
            started_at: sequence.started_at,
            ended_at: sequence.ended_at,
            frame_count: sequence.asset_ids.len() as u64,
            interval_seconds: sequence.interval_seconds,
            shortest_shutter_seconds: sequence.shortest_shutter_seconds,
            longest_shutter_seconds: sequence.longest_shutter_seconds,
            cover_asset_id: sequence.asset_ids[sequence.asset_ids.len() / 2].to_string(),
        }
    }
}

dto! {
    pub struct InheritedTagDto {
        pub keyword: String,
        #[ts(type = "number")]
        pub member_count: u64,
    }
}

dto! {
    pub struct GroupDetailDto {
        pub id: String,
        pub name: String,
        pub created_at: String,
        pub updated_at: String,
        #[ts(type = "number")]
        pub member_count: u64,
        pub manual_tags: Vec<String>,
        pub inherited_tags: Vec<InheritedTagDto>,
    }
}

dto! {
    pub enum JobStateDto {
        Queued,
        Running,
        Completed,
        Failed,
        Cancelled,
    }
}

dto! {
    pub struct JobCursorDto {
        pub updated_at: String,
        pub id: String,
    }
}

dto! {
    pub struct JobDto {
        pub id: String,
        /// The stored job kind, such as `ai_analysis`.
        pub kind: String,
        pub state: JobStateDto,
        pub attempts: u32,
        pub max_attempts: u32,
        pub created_at: String,
        pub updated_at: String,
        /// Unix seconds.
        #[ts(type = "number | null")]
        pub lease_expires_at: Option<i64>,
        pub last_error: Option<String>,
        /// `user` or `automatic`.
        pub origin: String,
        pub asset_id: Option<String>,
        /// A file name or folder shown for the job's target.
        pub target: Option<String>,
        /// The library folder the target belongs to.
        pub folder: Option<String>,
    }
}

dto! {
    pub struct JobPageDto {
        pub jobs: Vec<JobDto>,
        pub next: Option<JobCursorDto>,
    }
}

dto! {
    pub enum ThemeDto {
        System,
        Light,
        Dark,
    }
}

dto! {
    /// The interface language; `system` follows the operating system.
    pub enum LanguageDto {
        System,
        En,
        Es,
    }
}

dto! {
    pub enum BackendDto {
        Cpu,
        Cuda,
    }
}

dto! {
    pub struct SettingsDto {
        pub theme: ThemeDto,
        pub language: LanguageDto,
        pub backend: BackendDto,
        pub active_model_profile: Option<String>,
        pub analysis_paused: bool,
    }
}

dto! {
    /// Simultaneous hash streams as the Settings screen offers them. Rust
    /// decides the automatic value and the allowed range.
    pub struct HashingSettingsDto {
        /// The user's choice; `null` follows `automatic`.
        pub streams: Option<u32>,
        /// Streams used when no choice is made: half the logical CPUs.
        pub automatic: u32,
        /// The most streams allowed: one per logical CPU.
        pub max: u32,
    }
}

dto! {
    pub struct GpuDto {
        pub name: Option<String>,
        #[ts(type = "number | null")]
        pub memory_bytes: Option<u64>,
        pub driver_version: Option<String>,
    }
}

dto! {
    /// A pinned download the user places in a folder for setup.
    pub struct RequiredFileDto {
        /// The publisher's file name Mochi looks for.
        pub file_name: String,
        pub description: String,
        #[ts(type = "number")]
        pub size_bytes: u64,
    }
}

dto! {
    /// One processing backend as the Settings screen offers it. Rust decides
    /// availability and the recommendation; the interface only displays them.
    pub struct BackendOptionDto {
        pub backend: BackendDto,
        pub label: String,
        pub available: bool,
        /// Why the backend cannot be used, when it is unavailable.
        pub reason: Option<String>,
        pub runtime_installed: bool,
        /// Certified for this device by the support matrix.
        pub verified: bool,
        pub images_per_hour: f64,
        /// `measured` on this machine or `reference` from the feasibility runs.
        pub rate_source: String,
        pub quality_note: Option<String>,
        pub recommended: bool,
        /// Files this backend's runtime is installed from.
        pub required_files: Vec<RequiredFileDto>,
    }
}

dto! {
    pub struct SystemCapabilitiesDto {
        pub os: String,
        pub architecture: String,
        pub logical_cpus: Option<u32>,
        pub cpu_features: Vec<String>,
        #[ts(type = "number | null")]
        pub memory_bytes: Option<u64>,
        /// `detected`, `unavailable`, or `notProbed`.
        pub gpu_probe: String,
        pub gpus: Vec<GpuDto>,
        pub backends: Vec<BackendOptionDto>,
    }
}

dto! {
    pub enum ModelStateDto {
        NotInstalled,
        Installed,
        Active,
    }
}

dto! {
    pub struct ModelProfileDto {
        pub id: String,
        pub name: String,
        pub description: String,
        #[ts(type = "number")]
        pub size_bytes: u64,
        pub state: ModelStateDto,
        /// Pinned by version and SHA-256 and verified before use.
        pub verified: bool,
        pub verified_at: Option<String>,
        /// Files the model is set up from.
        pub required_files: Vec<RequiredFileDto>,
    }
}

dto! {
    pub struct AiSetupResultDto {
        pub model_ready: bool,
        pub installed_runtimes: Vec<BackendDto>,
        /// Descriptions of pinned files that were not found in the folder.
        pub missing: Vec<String>,
    }
}

dto! {
    /// One pinned file Mochi offers to download.
    pub struct DownloadItemDto {
        pub artifact_id: String,
        pub file_name: String,
        pub description: String,
        #[ts(type = "number")]
        pub size_bytes: u64,
        /// The host serving the file, such as `huggingface.co`.
        pub source: String,
        /// `model`, `cpu`, or `cuda`.
        pub purpose: String,
    }
}

dto! {
    /// What Mochi would download to set itself up, shown for approval.
    pub struct DownloadPlanDto {
        pub items: Vec<DownloadItemDto>,
        #[ts(type = "number")]
        pub total_bytes: u64,
        /// Downloads plus extracted runtimes and a margin.
        #[ts(type = "number")]
        pub required_bytes: u64,
        #[ts(type = "number | null")]
        pub free_bytes: Option<u64>,
        pub enough_space: bool,
        /// Where downloaded files are kept.
        pub destination: String,
        pub note: Option<String>,
    }
}

dto! {
    #[derive(Default)]
    pub struct AiDownloadStatusDto {
        pub running: bool,
        pub artifact_id: Option<String>,
        pub description: String,
        /// `downloading`, `verifying`, `installing`, `done`, `failed`, or `cancelled`.
        pub stage: String,
        #[ts(type = "number")]
        pub done: u64,
        #[ts(type = "number")]
        pub total: u64,
        #[ts(type = "number")]
        pub overall_done: u64,
        #[ts(type = "number")]
        pub overall_total: u64,
        pub message: Option<String>,
        pub result: Option<AiSetupResultDto>,
    }
}

dto! {
    pub struct AiSetupProgressDto {
        pub description: String,
        #[ts(type = "number")]
        pub done: u64,
        #[ts(type = "number")]
        pub total: u64,
    }
}

dto! {
    #[serde(tag = "kind")]
    pub enum AnalysisScopeDto {
        #[serde(rename_all = "camelCase")]
        Assets { asset_ids: Vec<String> },
        #[serde(rename_all = "camelCase")]
        Group { group_id: String },
        Filter { filter: Box<LibraryFilterDto> },
    }
}

dto! {
    /// An analysis plugin as Settings shows it (ADR 0025).
    pub struct AnalysisPluginDto {
        pub id: String,
        pub name: String,
        pub summary: String,
        /// Every tag the plugin can add.
        pub tags: Vec<String>,
        pub enabled: bool,
        /// Images with a result of the plugin's current version.
        #[ts(type = "number")]
        pub images: u64,
        /// Queued or running model questions.
        #[ts(type = "number")]
        pub pending: u64,
    }
}

impl From<mochi_db::PluginStatus> for AnalysisPluginDto {
    fn from(status: mochi_db::PluginStatus) -> Self {
        Self {
            id: status.id.to_owned(),
            name: status.name.to_owned(),
            summary: status.summary.to_owned(),
            tags: status.tags.into_iter().map(str::to_owned).collect(),
            enabled: status.enabled,
            images: status.images,
            pending: status.pending,
        }
    }
}

dto! {
    /// What **Run on analyzed images** did.
    pub struct PluginRunDto {
        /// Images queued for the model's questions.
        #[ts(type = "number")]
        pub queued: u64,
        /// Images tagged right away by a computed plugin.
        #[ts(type = "number")]
        pub computed: u64,
        /// Images that already had a result or a queued job.
        #[ts(type = "number")]
        pub skipped: u64,
    }
}

dto! {
    pub struct AnalysisRequestDto {
        #[ts(type = "number")]
        pub queued: u64,
        #[ts(type = "number")]
        pub already_analyzed: u64,
        #[ts(type = "number")]
        pub already_queued: u64,
        /// Scene-pack embeddings queued. Zero while the pack is off.
        #[ts(type = "number")]
        pub scene_queued: u64,
        /// Chosen images with an embedding or a queued one already.
        #[ts(type = "number")]
        pub scene_already: u64,
        /// Animal detections queued for chosen images with a scene
        /// embedding. Zero while the animal pack is off.
        #[ts(type = "number")]
        pub animal_queued: u64,
    }
}

dto! {
    pub enum RuntimeStateDto {
        Stopped,
        Starting,
        Ready,
        FellBack,
        Failed,
    }
}

dto! {
    pub struct AnalysisStatusDto {
        #[ts(type = "number")]
        pub queued: u64,
        #[ts(type = "number")]
        pub running: u64,
        #[ts(type = "number")]
        pub failed: u64,
        #[ts(type = "number")]
        pub cancelled: u64,
        #[ts(type = "number")]
        pub completed: u64,
        pub paused: bool,
        pub current_asset_id: Option<String>,
        pub current_file: Option<String>,
        pub current_started_at: Option<String>,
        pub runtime: RuntimeStateDto,
        pub backend: Option<BackendDto>,
        /// Why the runtime fell back to CPU or failed.
        pub runtime_reason: Option<String>,
        pub images_per_hour: Option<f64>,
        #[ts(type = "number | null")]
        pub eta_seconds: Option<u64>,
    }
}

impl From<FacetValue> for FacetValueDto {
    fn from(value: FacetValue) -> Self {
        Self {
            id: value.id,
            label: value.label,
            count: value.count,
        }
    }
}

fn facet_values(values: Vec<FacetValue>) -> Vec<FacetValueDto> {
    values.into_iter().map(Into::into).collect()
}

impl From<FacetCounts> for LibraryFacetsDto {
    fn from(FacetCounts { facets, stale }: FacetCounts) -> Self {
        Self {
            years: facet_values(facets.years),
            months: facet_values(facets.months),
            camera_models: facet_values(facets.camera_models),
            lenses: facet_values(facets.lenses),
            iso: facet_values(facets.iso),
            apertures: facet_values(facets.apertures),
            focal_lengths: facet_values(facets.focal_lengths),
            tags: facet_values(facets.tags),
            categories: facet_values(facets.categories),
            stale,
        }
    }
}

impl From<GroupSummary> for GroupSummaryDto {
    fn from(group: GroupSummary) -> Self {
        Self {
            id: group.id.to_string(),
            name: group.name,
            member_count: group.member_count,
            cover_asset_id: group.cover_asset_id.map(|id| id.to_string()),
            manual_tags: group.manual_tags,
        }
    }
}

impl From<GroupDetail> for GroupDetailDto {
    fn from(group: GroupDetail) -> Self {
        Self {
            id: group.id.to_string(),
            name: group.name,
            created_at: group.created_at,
            updated_at: group.updated_at,
            member_count: group.member_count,
            manual_tags: group.manual_tags,
            inherited_tags: group
                .inherited_tags
                .into_iter()
                .map(|tag| InheritedTagDto {
                    keyword: tag.keyword,
                    member_count: tag.member_count,
                })
                .collect(),
        }
    }
}

impl From<JobState> for JobStateDto {
    fn from(state: JobState) -> Self {
        match state {
            JobState::Queued => Self::Queued,
            JobState::Running => Self::Running,
            JobState::Completed => Self::Completed,
            JobState::Failed => Self::Failed,
            JobState::Cancelled => Self::Cancelled,
        }
    }
}

impl From<JobStateDto> for JobState {
    fn from(state: JobStateDto) -> Self {
        match state {
            JobStateDto::Queued => Self::Queued,
            JobStateDto::Running => Self::Running,
            JobStateDto::Completed => Self::Completed,
            JobStateDto::Failed => Self::Failed,
            JobStateDto::Cancelled => Self::Cancelled,
        }
    }
}

#[cfg(test)]
mod tests {
    use mochi_db::IndexingProgress;
    use mochi_indexer::Throughput;

    use super::{FolderHashingDto, HashingSpeedDto, IndexingProgressDto, file_name};

    fn pending(files: u64, sized: u64, bytes: u64) -> IndexingProgress {
        IndexingProgress {
            hashed: 10,
            pending: files,
            pending_sized: sized,
            pending_bytes: bytes,
            ..IndexingProgress::default()
        }
    }

    const SPEED: Throughput = Throughput {
        bytes_per_second: 100.0,
        files_per_second: 2.0,
    };

    #[test]
    fn time_left_follows_the_data_left() {
        let progress = pending(4, 4, 1_000);
        assert_eq!(
            IndexingProgressDto::from(progress).remaining_bytes,
            Some(1_000)
        );
        let speed = HashingSpeedDto::new(&progress, SPEED);
        assert_eq!(speed.bytes_per_second, 100);
        assert_eq!(speed.seconds_left, Some(10));
    }

    #[test]
    fn unsized_files_count_as_the_average_sized_one() {
        // Two of four files were queued before sizes were recorded.
        let progress = pending(4, 2, 600);
        assert_eq!(
            IndexingProgressDto::from(progress).remaining_bytes,
            Some(1_200)
        );
        assert_eq!(
            HashingSpeedDto::new(&progress, SPEED).seconds_left,
            Some(12)
        );
    }

    #[test]
    fn without_sizes_time_left_follows_the_file_count() {
        let progress = pending(9, 0, 0);
        assert_eq!(IndexingProgressDto::from(progress).remaining_bytes, None);
        assert_eq!(HashingSpeedDto::new(&progress, SPEED).seconds_left, Some(5));
    }

    fn folder(hashed: u64, speed: Option<HashingSpeedDto>) -> FolderHashingDto {
        FolderHashingDto {
            source_id: String::new(),
            display_path: String::new(),
            volume_label: None,
            indexing: IndexingProgressDto::from(IndexingProgress {
                hashed,
                pending: 100 - hashed,
                ..IndexingProgress::default()
            }),
            speed,
        }
    }

    #[test]
    fn folders_on_two_disks_add_speeds_and_wait_for_the_slower() {
        let fast = HashingSpeedDto {
            bytes_per_second: 200,
            files_per_second: 4.0,
            seconds_left: Some(60),
        };
        let slow = HashingSpeedDto {
            bytes_per_second: 25,
            files_per_second: 0.5,
            seconds_left: Some(900),
        };
        let total =
            HashingSpeedDto::total(&[folder(10, Some(fast.clone())), folder(10, Some(slow))])
                .unwrap();
        assert_eq!(total.bytes_per_second, 225);
        assert_eq!(total.files_per_second, 4.5);
        assert_eq!(total.seconds_left, Some(900));
        // While one folder is still measuring, the total has no time left.
        let measuring = HashingSpeedDto::total(&[folder(10, Some(fast)), folder(10, None)]);
        assert_eq!(measuring.unwrap().seconds_left, None);
        assert_eq!(HashingSpeedDto::total(&[folder(10, None)]), None);
    }

    #[test]
    fn nothing_left_has_no_time_left() {
        let progress = pending(0, 0, 0);
        assert_eq!(IndexingProgressDto::from(progress).remaining_bytes, Some(0));
        assert_eq!(HashingSpeedDto::new(&progress, SPEED).seconds_left, None);
    }

    #[test]
    fn tile_names_come_from_either_separator() {
        assert_eq!(file_name("2026/trip/IMG_1.CR3"), "IMG_1.CR3");
        assert_eq!(file_name("2026\\trip\\IMG_2.CR3"), "IMG_2.CR3");
        assert_eq!(file_name("IMG_3.CR3"), "IMG_3.CR3");
    }

    #[test]
    fn facets_report_whether_they_are_stale() {
        let counts = mochi_db::FacetCounts {
            facets: mochi_db::LibraryFacets::default(),
            stale: true,
        };
        let json = serde_json::to_value(super::LibraryFacetsDto::from(counts)).unwrap();
        assert_eq!(json["stale"], true);
    }
}

dto! {
    /// A folder Mochi keeps files in.
    pub struct StorageFolderDto {
        /// `cache` or `models`.
        pub kind: String,
        pub path: String,
        pub default_path: String,
        pub is_default: bool,
        /// The chosen folder was missing at startup; the default is in use.
        pub unavailable: bool,
    }
}

dto! {
    /// Whether Mochi still uses the folders kept from when it was called Loupe.
    pub struct LegacyFoldersDto {
        pub in_use: bool,
        /// A requested rename failed, so the Loupe folders are still in use.
        pub rename_failed: bool,
    }
}

dto! {
    pub struct StorageDto {
        /// Holds the library database and settings; it does not move.
        pub data_folder: String,
        pub cache: StorageFolderDto,
        pub models: StorageFolderDto,
        pub moving: Option<StorageMoveStatusDto>,
    }
}

dto! {
    /// A folder move described for approval.
    pub struct StorageMovePlanDto {
        pub id: String,
        pub kind: String,
        pub from: String,
        pub to: String,
        #[ts(type = "number")]
        pub total_bytes: u64,
        #[ts(type = "number")]
        pub file_count: u64,
        #[ts(type = "number | null")]
        pub free_bytes: Option<u64>,
        pub warnings: Vec<String>,
    }
}

dto! {
    pub struct StorageMoveStatusDto {
        pub running: bool,
        pub kind: String,
        /// `waiting`, `copying`, `switching`, `restarting`, or `failed`.
        pub stage: String,
        #[ts(type = "number")]
        pub done_bytes: u64,
        #[ts(type = "number")]
        pub total_bytes: u64,
        pub message: Option<String>,
    }
}

dto! {
    /// The Mochi plug-in for Lightroom Classic (ADR 0030).
    pub enum LightroomPluginStatusDto {
        /// Lightroom Classic does not run on this system.
        Unsupported,
        /// Lightroom Classic has not been opened by this user.
        NotDetected,
        NotInstalled,
        /// Installed by another version of Mochi; needs an update.
        Outdated,
        Installed,
    }
}

dto! {
    pub struct LightroomPluginDto {
        pub status: LightroomPluginStatusDto,
        /// On Linux, where Lightroom Classic can run under Wine; absent
        /// elsewhere.
        pub wine: Option<LightroomWineDto>,
    }
}

dto! {
    /// Lightroom Classic under Wine on Linux (ADR 0030).
    pub struct LightroomWineDto {
        /// The Wine folder in use, once set up.
        pub prefix: Option<String>,
        /// The name of the shortcut that starts Lightroom, once set up.
        pub shortcut: Option<String>,
        /// The Wine launcher that shortcut runs, such as "Neutron", or
        /// "Wine"; absent before setup.
        pub launcher: Option<String>,
        /// Before setup: a Lightroom shortcut found with its Wine folder.
        pub found: Option<LightroomWineFoundDto>,
    }
}

dto! {
    pub struct LightroomWineFoundDto {
        pub shortcut: String,
        pub prefix: String,
        /// The Wine launcher the shortcut runs, such as "Neutron", or "Wine".
        pub launcher: String,
    }
}

dto! {
    /// Whether LightCraft is installed (ADR 0033).
    pub struct LightcraftDto {
        pub installed: bool,
    }
}

dto! {
    /// Pixel editors installed here (ADR 0039).
    pub struct PixelEditorsDto {
        pub photoshop: bool,
        pub photocraft: bool,
    }
}

dto! {
    /// Images opened in a pixel editor. Images left out are counted.
    pub struct OpenedInEditorDto {
        #[ts(type = "number")]
        pub opened: u64,
        /// Camera RAW files the editor cannot open.
        #[ts(type = "number")]
        pub skipped_raw: u64,
        /// Images whose copies are all in offline folders.
        #[ts(type = "number")]
        pub offline: u64,
        /// Images with no file left.
        #[ts(type = "number")]
        pub missing: u64,
        /// Images whose path cannot be named on this system.
        #[ts(type = "number")]
        pub unrepresentable: u64,
    }
}

dto! {
    /// A group added to LightCraft. Images left out are counted.
    pub struct OpenedInLightcraftDto {
        /// Photos LightCraft added in place.
        #[ts(type = "number")]
        pub added: u64,
        /// Photos LightCraft already had, now in the group's album too.
        #[ts(type = "number")]
        pub already_there: u64,
        /// Files LightCraft could not add.
        #[ts(type = "number")]
        pub failed: u64,
        /// Images whose folders are offline.
        #[ts(type = "number")]
        pub offline: u64,
        /// Images with no file left on disk.
        #[ts(type = "number")]
        pub missing: u64,
        /// Images whose paths cannot be given to LightCraft.
        #[ts(type = "number")]
        pub unrepresentable: u64,
        /// Mochi started LightCraft for this request.
        pub lightcraft_started: bool,
        /// The user stopped the handoff; what was added stays.
        pub cancelled: bool,
    }
}

dto! {
    /// How far a LightCraft handoff has got (`lightcraft-progress`).
    pub struct LightcraftProgressDto {
        /// The group sent, or the request id the interface gave for images
        /// chosen in the library.
        pub group_id: String,
        /// Files LightCraft has handled.
        #[ts(type = "number")]
        pub done: u64,
        #[ts(type = "number")]
        pub total: u64,
    }
}

dto! {
    /// A group sent to Lightroom Classic. Images left out are counted.
    pub struct OpenedInLightroomDto {
        /// Images handed to Lightroom Classic.
        #[ts(type = "number")]
        pub sent: u64,
        /// Images whose folders are offline.
        #[ts(type = "number")]
        pub offline: u64,
        /// Images with no file left on disk.
        #[ts(type = "number")]
        pub missing: u64,
        /// Images whose paths Lightroom Classic cannot be given.
        #[ts(type = "number")]
        pub unrepresentable: u64,
        /// Lightroom Classic was started or brought forward; otherwise the
        /// group opens the next time it starts.
        pub lightroom_started: bool,
    }
}

dto! {
    /// An exported library checked and staged to replace this one when Mochi
    /// restarts (ADR 0036).
    pub struct LibraryImportStagedDto {
        #[ts(type = "number")]
        pub images: u64,
        #[ts(type = "number")]
        pub folders: u64,
    }
}

dto! {
    /// What the library import applied at this start did (ADR 0036).
    pub struct LibraryImportedDto {
        /// The import was not applied; the previous library is in use.
        pub failed: bool,
        #[ts(type = "number")]
        pub folders: u64,
        /// The library came from another kind of system; its folders must
        /// be located again.
        pub other_system: bool,
        /// Files whose paths this system cannot name; they turn up missing.
        #[ts(type = "number")]
        pub unconvertible_paths: u64,
        /// Images whose previews are not on this computer; a rescan of their
        /// folders makes them again.
        #[ts(type = "number")]
        pub missing_previews: u64,
    }
}

impl LibraryImportedDto {
    pub(crate) const fn failed() -> Self {
        Self {
            failed: true,
            folders: 0,
            other_system: false,
            unconvertible_paths: 0,
            missing_previews: 0,
        }
    }
}

dto! {
    pub struct ExportedDatabaseDto {
        pub path: String,
        #[ts(type = "number")]
        pub size_bytes: u64,
    }
}

dto! {
    pub struct AnimalPackDto {
        /// The scene pack is set up; the animal pack runs on it.
        pub scene_ready: bool,
        pub installed: bool,
        /// The worker passed its self-test and names animals.
        pub active: bool,
        /// Animal tags are shown.
        pub enabled: bool,
        /// Why the installed pack could not start, if it could not.
        pub problem: Option<String>,
        /// What setting it up downloads.
        #[ts(type = "number")]
        pub download_bytes: u64,
        /// Images the detector has looked at.
        #[ts(type = "number")]
        pub detected: u64,
        /// Of those, images with at least one animal.
        #[ts(type = "number")]
        pub with_animals: u64,
        /// Queued or running detections.
        #[ts(type = "number")]
        pub pending: u64,
        /// Candidate images not looked at yet.
        #[ts(type = "number")]
        pub missing: u64,
        /// Scene-tagged images not yet checked for being candidates.
        #[ts(type = "number")]
        pub unknown: u64,
        /// Rough time to look at the missing images on this computer.
        #[ts(type = "number")]
        pub estimated_seconds: u64,
        /// Images whose tags are being rebuilt.
        #[ts(type = "number")]
        pub updating: u64,
        /// What the installed files take on disk.
        #[ts(type = "number")]
        pub disk_bytes: u64,
    }
}

dto! {
    /// The scene pack as Settings shows it (plan §6.7, ADR 0029).
    pub struct ScenePackDto {
        /// Whether this computer can run it at all.
        pub available: bool,
        pub installed: bool,
        /// The worker passed its self-test and embeds images.
        pub active: bool,
        /// Scene tags are shown.
        pub enabled: bool,
        /// Why the installed pack could not start, if it could not.
        pub problem: Option<String>,
        /// Every tag the pack can add.
        pub tags: Vec<String>,
        #[ts(type = "number")]
        pub embedded: u64,
        /// Queued or running embeddings.
        #[ts(type = "number")]
        pub pending: u64,
        /// Previewed images without an embedding.
        #[ts(type = "number")]
        pub missing: u64,
        /// Rough time to embed the missing images on this computer.
        #[ts(type = "number")]
        pub estimated_seconds: u64,
        /// Images whose tags are being rebuilt, for example after the
        /// switch changed; tags appear or disappear as this reaches zero.
        #[ts(type = "number")]
        pub updating: u64,
        /// What the installed model and runtime take on disk.
        #[ts(type = "number")]
        pub disk_bytes: u64,
    }
}

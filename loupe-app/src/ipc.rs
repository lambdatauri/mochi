//! Narrow, typed IPC between the Rust core and the React interface (plan §2.4).
//!
//! These DTOs are the only shapes the frontend sees. TypeScript definitions
//! are generated from them into `ui/src/bindings` by `cargo test`; CI checks
//! that the committed bindings are current.

use loupe_core::preview::{PreviewErrorKind, PreviewOrigin, RawMetadata};
use loupe_db::{
    AssetAvailability, AssetCursor, AssetDetail, AssetPage, Dashboard, LibraryAsset,
    LocationAvailability, PreviewRecord, PreviewState, QueueDepth, SearchAssetPage, SourceSummary,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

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
    pub struct DashboardDto {
        #[ts(type = "number")]
        pub unique_images: u64,
        #[ts(type = "number")]
        pub file_copies: u64,
        #[ts(type = "number")]
        pub duplicate_copies: u64,
        #[ts(type = "number")]
        pub offline_images: u64,
        #[ts(type = "number")]
        pub sources: u64,
        #[ts(type = "number")]
        pub previews_ready: u64,
        #[ts(type = "number")]
        pub previews_failed: u64,
        pub scans: QueueDto,
        pub hashing: QueueDto,
        pub previews: QueueDto,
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
    }
}

dto! {
    pub struct CursorDto {
        pub discovered_at: String,
        pub asset_id: String,
    }
}

dto! {
    pub struct AssetPageDto {
        pub assets: Vec<AssetTileDto>,
        pub next: Option<CursorDto>,
    }
}

dto! {
    pub struct SearchAssetPageDto {
        pub assets: Vec<AssetTileDto>,
        #[ts(type = "number | null")]
        pub next: Option<i64>,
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
        pub preview: Option<PreviewDto>,
        pub metadata: Option<MetadataDto>,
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

impl From<Dashboard> for DashboardDto {
    fn from(dashboard: Dashboard) -> Self {
        Self {
            unique_images: dashboard.counts.unique_images,
            file_copies: dashboard.counts.file_copies,
            duplicate_copies: dashboard.counts.duplicate_copies,
            offline_images: dashboard.counts.offline_images,
            sources: dashboard.sources,
            previews_ready: dashboard.previews_ready,
            previews_failed: dashboard.previews_failed,
            scans: dashboard.scans.into(),
            hashing: dashboard.hashing.into(),
            previews: dashboard.previews.into(),
        }
    }
}

impl From<SourceSummary> for SourceDto {
    fn from(source: SourceSummary) -> Self {
        Self {
            id: source.id.to_string(),
            display_path: source.display_path,
            online: source.online,
            file_copies: source.file_copies,
            scanned: source.scan_generation > 0,
        }
    }
}

fn file_name(display_path: &str) -> String {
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
        }
    }
}

impl From<AssetCursor> for CursorDto {
    fn from(cursor: AssetCursor) -> Self {
        Self {
            discovered_at: cursor.discovered_at,
            asset_id: cursor.asset_id.to_string(),
        }
    }
}

impl From<AssetPage> for AssetPageDto {
    fn from(page: AssetPage) -> Self {
        Self {
            assets: page.assets.into_iter().map(Into::into).collect(),
            next: page.next.map(Into::into),
        }
    }
}

impl From<SearchAssetPage> for SearchAssetPageDto {
    fn from(page: SearchAssetPage) -> Self {
        Self {
            assets: page.assets.into_iter().map(Into::into).collect(),
            next: page.next,
        }
    }
}

const fn origin_name(origin: PreviewOrigin) -> &'static str {
    match origin {
        PreviewOrigin::Embedded => "embedded",
        PreviewOrigin::HalfSizeDemosaic => "halfSizeDemosaic",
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
            preview: detail.preview.map(Into::into),
            metadata: detail.metadata.map(Into::into),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn tile_names_come_from_either_separator() {
        assert_eq!(file_name("2026/trip/IMG_1.CR3"), "IMG_1.CR3");
        assert_eq!(file_name("2026\\trip\\IMG_2.CR3"), "IMG_2.CR3");
        assert_eq!(file_name("IMG_3.CR3"), "IMG_3.CR3");
    }
}

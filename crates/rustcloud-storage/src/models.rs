//! Serializable domain records persisted in SQLite and the disk cache.

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use rustcloud_core::TrackId;
use serde::{Deserialize, Serialize};

pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Cached SoundCloud track metadata stored in the `tracks` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRecord {
    pub id: TrackId,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<u64>,
    pub genre: Option<String>,
    pub duration_sec: u32,
    pub artwork_url: Option<String>,
    pub permalink_url: Option<String>,
    pub stream_url: Option<String>,
    pub waveform_url: Option<String>,
    pub play_count: u64,
    pub like_count: u64,
    pub downloadable: bool,
    pub updated_at: i64,
}

impl TrackRecord {
    /// Creates a minimal track record with the current timestamp.
    pub fn new(id: TrackId, title: impl Into<String>, artist: impl Into<String>) -> Self {
        Self {
            id,
            title: title.into(),
            artist: artist.into(),
            artist_id: None,
            genre: None,
            duration_sec: 0,
            artwork_url: None,
            permalink_url: None,
            stream_url: None,
            waveform_url: None,
            play_count: 0,
            like_count: 0,
            downloadable: false,
            updated_at: now_unix_secs(),
        }
    }
}

/// Cached artist profile stored in the `artists` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRecord {
    pub id: u64,
    pub username: String,
    pub permalink_url: Option<String>,
    pub avatar_url: Option<String>,
    pub followers_count: u64,
    pub updated_at: i64,
}

impl ArtistRecord {
    /// Creates a minimal artist record with the current timestamp.
    pub fn new(id: u64, username: impl Into<String>) -> Self {
        Self {
            id,
            username: username.into(),
            permalink_url: None,
            avatar_url: None,
            followers_count: 0,
            updated_at: now_unix_secs(),
        }
    }
}

/// Cached playlist stored in the `playlists` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistRecord {
    pub id: u64,
    pub title: String,
    pub user_id: Option<u64>,
    pub artwork_url: Option<String>,
    pub track_count: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

impl PlaylistRecord {
    /// Creates a minimal playlist record with the current timestamp.
    pub fn new(id: u64, title: impl Into<String>) -> Self {
        let now = now_unix_secs();
        Self {
            id,
            title: title.into(),
            user_id: None,
            artwork_url: None,
            track_count: 0,
            created_at: now,
            updated_at: now,
        }
    }
}

/// One playback event stored in the `history` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub track_id: TrackId,
    pub played_at: i64,
    pub ms_played: u32,
}

/// Kind of payload kept by the disk cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheKind {
    /// Audio stream chunks or full downloaded tracks used by the cache.
    #[default]
    Audio,
    /// Resized album artwork.
    Cover,
    /// Track waveform samples JSON.
    Waveform,
    /// Anything else.
    Other,
}

impl CacheKind {
    /// Stable lowercase identifier stored in SQLite.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Cover => "cover",
            Self::Waveform => "waveform",
            Self::Other => "other",
        }
    }

    /// Parses a `CacheKind` previously produced by [`CacheKind::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "audio" => Some(Self::Audio),
            "cover" => Some(Self::Cover),
            "waveform" => Some(Self::Waveform),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

impl fmt::Display for CacheKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CacheKind {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse(value).ok_or_else(|| format!("unknown cache kind: {value}"))
    }
}

/// Metadata row mirrored into the `cache_entries` table for SQL reporting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntryRecord {
    pub key: String,
    pub kind: CacheKind,
    pub size_bytes: u64,
    pub last_access: i64,
    pub path: String,
}

/// Lifecycle state of an offline download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfflineStatus {
    #[default]
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl OfflineStatus {
    /// Stable lowercase identifier stored in SQLite.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses a status previously produced by [`OfflineStatus::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "downloading" => Some(Self::Downloading),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

impl fmt::Display for OfflineStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OfflineStatus {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse(value).ok_or_else(|| format!("unknown offline status: {value}"))
    }
}

/// A queued or completed offline track download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineDownload {
    pub track_id: TrackId,
    pub playlist_id: Option<u64>,
    pub status: OfflineStatus,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub file_path: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl OfflineDownload {
    /// Creates a new queued download entry with the current timestamp.
    pub fn new(track_id: TrackId) -> Self {
        let now = now_unix_secs();
        Self {
            track_id,
            playlist_id: None,
            status: OfflineStatus::Queued,
            bytes_done: 0,
            bytes_total: 0,
            file_path: None,
            error: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Replay gain / loudness analysis cached per track.
#[derive(Debug, Clone, PartialEq)]
pub struct LoudnessMeta {
    pub track_id: TrackId,
    pub integrated_lufs: f32,
    pub true_peak: f32,
    pub sample_rate: u32,
    pub updated_at: i64,
}

impl LoudnessMeta {
    /// Creates loudness metadata with the current timestamp.
    pub fn new(track_id: TrackId, integrated_lufs: f32, true_peak: f32) -> Self {
        Self {
            track_id,
            integrated_lufs,
            true_peak,
            sample_rate: 0,
            updated_at: now_unix_secs(),
        }
    }
}

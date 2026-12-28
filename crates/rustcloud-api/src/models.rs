//! SoundCloud API v2 domain models and tolerant response parsers.

use std::fmt;

use rustcloud_core::{StreamCodec, TrackId};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::error::{ApiError, Result};

fn de_u64_or_default<'de, D>(deserializer: D) -> std::result::Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<u64>::deserialize(deserializer)?.unwrap_or(0))
}

fn de_u32_or_default<'de, D>(deserializer: D) -> std::result::Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<u64>::deserialize(deserializer)?
        .map(|value| value.min(u64::from(u32::MAX)) as u32)
        .unwrap_or(0))
}

fn de_bool_or_default<'de, D>(deserializer: D) -> std::result::Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<bool>::deserialize(deserializer)?.unwrap_or(false))
}

fn de_string_or_default<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

fn de_filtered_vec<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let values = Option::<Vec<Option<T>>>::deserialize(deserializer)?;
    Ok(values
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>())
}

fn de_user_or_default<'de, D>(deserializer: D) -> std::result::Result<User, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<User>::deserialize(deserializer)?.unwrap_or_default())
}

fn de_default_or_none<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// SoundCloud user profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct User {
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub id: u64,
    #[serde(default)]
    pub urn: Option<String>,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub username: String,
    #[serde(default)]
    pub full_name: Option<String>,
    #[serde(default)]
    pub permalink_url: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub banner_url: Option<String>,
    #[serde(default)]
    pub visuals: Option<Value>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub followers_count: Option<u64>,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub followings_count: u64,
    #[serde(default)]
    pub track_count: Option<u64>,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub playlist_count: u64,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub likes_count: u64,
    #[serde(default, deserialize_with = "de_bool_or_default")]
    pub verified: bool,
}

impl User {
    /// Returns the avatar upgraded to a 500px variant when possible.
    pub fn best_avatar_url(&self) -> Option<String> {
        self.avatar_url
            .as_deref()
            .map(|url| upgrade_artwork_url(url, "t500x500"))
    }

    /// Returns the profile banner URL when SoundCloud exposes one (`banner_url` or v2 `visuals`).
    pub fn banner_url(&self) -> Option<&str> {
        self.banner_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .or_else(|| {
                let visuals_obj = self.visuals.as_ref()?;
                if visuals_obj.get("enabled").and_then(Value::as_bool) == Some(false) {
                    return None;
                }
                let visuals = visuals_obj.get("visuals")?.as_array()?;
                visuals.iter().find_map(|visual| {
                    if let Some(url) = visual
                        .get("visual_url")
                        .and_then(Value::as_str)
                        .filter(|url| !url.is_empty())
                    {
                        return Some(url);
                    }
                    let kind = visual.get("kind").and_then(Value::as_str).unwrap_or("");
                    if kind.contains("banner") {
                        visual
                            .get("url")
                            .and_then(Value::as_str)
                            .filter(|url| !url.is_empty())
                    } else {
                        None
                    }
                })
            })
    }
}

/// Transcoding container inside a track's `media` object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TrackMedia {
    #[serde(default, deserialize_with = "de_filtered_vec")]
    pub transcodings: Vec<Transcoding>,
}

/// Stream format of a transcoding entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TranscodingFormat {
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub protocol: String,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub mime_type: String,
}

/// One SoundCloud transcoding entry (`track.media.transcodings[]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Transcoding {
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub url: String,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub preset: String,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub duration: u64,
    #[serde(default, deserialize_with = "de_bool_or_default")]
    pub snipped: bool,
    #[serde(default)]
    pub format: TranscodingFormat,
}

impl Transcoding {
    fn haystack(&self) -> String {
        format!("{} {}", self.preset, self.format.mime_type).to_ascii_lowercase()
    }

    fn is_opus(&self) -> bool {
        self.haystack().contains("opus")
    }

    fn is_aac(&self) -> bool {
        let haystack = self.haystack();
        haystack.contains("mp4")
            || haystack.contains("aac")
            || self.preset.to_ascii_lowercase().starts_with("aac")
    }

    fn is_mp3(&self) -> bool {
        let haystack = self.haystack();
        haystack.contains("mpeg") || haystack.contains("mp3")
    }

    fn is_abr(&self) -> bool {
        let preset = self.preset.to_ascii_lowercase();
        preset.starts_with("abr") || preset.starts_with("abr_")
    }

    fn bitrate_kbps(&self) -> u32 {
        let preset = self.preset.to_ascii_lowercase();
        let bytes = preset.as_bytes();
        let mut best = 0u32;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit() {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'k')
                    && let Ok(value) = preset[start..i].parse::<u32>()
                {
                    best = best.max(value);
                }
            } else {
                i += 1;
            }
        }
        best
    }

    fn quality_score(&self, prefer_opus: bool) -> u64 {
        let codec_rank: u64 = if prefer_opus {
            if self.is_opus() {
                4
            } else if self.is_aac() {
                3
            } else if self.is_mp3() {
                2
            } else {
                1
            }
        } else if self.is_opus() {
            1
        } else if self.is_aac() {
            4
        } else if self.is_mp3() || self.format.protocol.eq_ignore_ascii_case("progressive") {
            3
        } else {
            2
        };
        codec_rank * 1_000_000
            + u64::from(self.bitrate_kbps()) * 1_000
            + u64::from(!self.snipped) * 100
    }
}

/// SoundCloud track metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Track {
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub id: u64,
    #[serde(default)]
    pub urn: Option<String>,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(rename = "duration", default, deserialize_with = "de_u64_or_default")]
    pub duration: u64,
    #[serde(rename = "full_duration", default)]
    pub full_duration_ms: Option<u64>,
    #[serde(default)]
    pub permalink_url: Option<String>,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub waveform_url: Option<String>,
    #[serde(default)]
    pub stream_url: Option<String>,
    #[serde(default, deserialize_with = "de_user_or_default")]
    pub user: User,
    #[serde(default)]
    pub media: TrackMedia,
    #[serde(default)]
    pub playback_count: Option<u64>,
    #[serde(default, alias = "favoritings_count")]
    pub likes_count: Option<u64>,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub reposts_count: u64,
    #[serde(
        default,
        alias = "comments_count",
        deserialize_with = "de_u64_or_default"
    )]
    pub comment_count: u64,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default, deserialize_with = "de_bool_or_default")]
    pub downloadable: bool,
    #[serde(default, deserialize_with = "de_bool_or_default")]
    pub streamable: bool,
    #[serde(default)]
    pub access: Option<String>,
    #[serde(default)]
    pub policy: Option<String>,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub tag_list: String,
    #[serde(default)]
    pub license: Option<String>,
}

impl Track {
    /// Stable core identifier used by storage and UI.
    pub fn track_id(&self) -> TrackId {
        TrackId(self.id)
    }

    /// Track duration rounded up to whole seconds.
    pub fn duration_secs(&self) -> u32 {
        let ms = if self.duration == 0 {
            self.full_duration_ms.unwrap_or(0)
        } else {
            self.duration
        };
        ms.div_ceil(1000).min(u64::from(u32::MAX)) as u32
    }

    /// Whether the API marks the track as streamable and includes media or a stream URL.
    /// Stub tracks (`{id, kind, policy}` with empty `media` and no `stream_url`) return `false`
    /// so callers batch-hydrate them via `tracks_by_ids`.
    pub fn is_playable(&self) -> bool {
        let policy_blocked = matches!(
            self.policy.as_deref(),
            Some("BLOCK") | Some("BLOCK_COUNTRY") | Some("BLOCKED")
        );
        let access_blocked = matches!(self.access.as_deref(), Some("blocked") | Some("BLOCK"));
        let has_stream = !self.media.transcodings.is_empty()
            || self.stream_url.as_deref().is_some_and(|u| !u.is_empty());
        !policy_blocked && !access_blocked && has_stream
    }

    /// Returns `true` when SoundCloud only exposes a preview snippet.
    pub fn is_snipped(&self) -> bool {
        matches!(self.policy.as_deref(), Some("SNIP") | Some("SNIPPED"))
    }

    /// Picks the best transcoding for the requested codec preference.
    ///
    /// ABR/SQ entries are skipped. With `prefer_opus = true` Opus (typically
    /// HLS) wins; otherwise AAC > MP3 > other, with bitrate breaking ties.
    pub fn preferred_transcoding(&self, prefer_opus: bool) -> Option<&Transcoding> {
        self.media
            .transcodings
            .iter()
            .filter(|transcoding| !transcoding.is_abr() && !transcoding.url.is_empty())
            .max_by_key(|transcoding| transcoding.quality_score(prefer_opus))
    }

    /// Artwork URL upgraded to the 500px variant when available.
    pub fn best_artwork_url(&self) -> Option<String> {
        self.artwork_url
            .as_deref()
            .map(|url| upgrade_artwork_url(url, "t500x500"))
    }

    /// Artist display name, falling back to an empty string.
    pub fn artist_name(&self) -> &str {
        self.user.username.as_str()
    }
}

/// Upgrades a SoundCloud artwork/avatar URL to the requested size suffix.
///
/// `size` is the part after the dash, for example `t500x500` or `t300x300`.
pub fn upgrade_artwork_url(url: &str, size: &str) -> String {
    let replacement = format!("-{size}");
    for suffix in ["-large", "-t300x300", "-small", "-tiny", "-badge", "-mini"] {
        if let Some(idx) = url.rfind(suffix) {
            let mut out = String::with_capacity(url.len() + replacement.len());
            out.push_str(&url[..idx]);
            out.push_str(&replacement);
            out.push_str(&url[idx + suffix.len()..]);
            return out;
        }
    }
    url.to_owned()
}

/// SoundCloud playlist or album.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Playlist {
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub urn: Option<String>,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "duration", default, deserialize_with = "de_u64_or_default")]
    pub duration_ms: u64,
    #[serde(default, deserialize_with = "de_u32_or_default")]
    pub track_count: u32,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub calculated_artwork_url: Option<String>,
    #[serde(default)]
    pub permalink_url: Option<String>,
    #[serde(default, deserialize_with = "de_user_or_default")]
    pub user: User,
    #[serde(default, deserialize_with = "de_filtered_vec")]
    pub tracks: Vec<Track>,
    #[serde(default, deserialize_with = "de_bool_or_default")]
    pub is_album: bool,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub likes_count: u64,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub reposts_count: u64,
    #[serde(default, deserialize_with = "de_bool_or_default")]
    pub streamable: bool,
    #[serde(default)]
    pub kind: Option<String>,
}

impl Playlist {
    /// Artwork URL upgraded to the 500px variant when available.
    pub fn best_artwork_url(&self) -> Option<String> {
        self.artwork_url
            .as_deref()
            .map(|url| upgrade_artwork_url(url, "t500x500"))
    }
}

/// Timed comment attached to a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Comment {
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub id: u64,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub track_id: u64,
    #[serde(default, deserialize_with = "de_u64_or_default")]
    pub timestamp: u64,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub body: String,
    #[serde(default, deserialize_with = "de_user_or_default")]
    pub user: User,
    #[serde(default)]
    pub created_at: Option<String>,
}

impl Comment {
    /// Playback position of the comment in whole seconds.
    pub fn timestamp_secs(&self) -> u32 {
        (self.timestamp / 1000).min(u64::from(u32::MAX)) as u32
    }

    /// Alias for [`Self::timestamp`] kept for callers using a unit suffix.
    pub const fn timestamp_ms(&self) -> u64 {
        self.timestamp
    }
}

/// SoundCloud waveform JSON (`wave.sndcdn.com/...json`).
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct Waveform {
    /// Source width in pixels, when provided by SoundCloud.
    pub width: u32,
    /// Source height in pixels, when provided by SoundCloud.
    pub height: u32,
    /// Samples (non-negative amplitudes) as reported by SoundCloud.
    pub samples: Vec<u32>,
}

impl<'de> Deserialize<'de> for Waveform {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Ok(Self::from_value(&value))
    }
}

impl Waveform {
    /// Builds a waveform from either a JSON object or a bare sample array.
    pub fn from_value(value: &Value) -> Self {
        match value {
            Value::Array(items) => Self {
                width: 0,
                height: 0,
                samples: parse_samples(items),
            },
            Value::Object(map) => {
                let width = map
                    .get("width")
                    .and_then(Value::as_u64)
                    .map_or(0, |v| v.min(u64::from(u32::MAX)) as u32);
                let height = map
                    .get("height")
                    .and_then(Value::as_u64)
                    .map_or(0, |v| v.min(u64::from(u32::MAX)) as u32);
                let samples = map
                    .get("samples")
                    .and_then(Value::as_array)
                    .map(|items| parse_samples(items))
                    .unwrap_or_default();
                Self {
                    width,
                    height,
                    samples,
                }
            }
            _ => Self::default(),
        }
    }

    /// Down-samples into `buckets` peaks, keeping the maximum value per bucket.
    ///
    /// Returns an empty vector for an empty waveform or `buckets == 0`.
    pub fn downsample(&self, buckets: usize) -> Vec<f32> {
        if buckets == 0 || self.samples.is_empty() {
            return Vec::new();
        }
        let len = self.samples.len();
        (0..buckets)
            .map(|bucket| {
                let start = bucket * len / buckets;
                let end = (((bucket + 1) * len) / buckets).max(start + 1).min(len);
                self.samples[start..end].iter().copied().max().unwrap_or(0) as f32
            })
            .collect()
    }

    /// Down-samples to `buckets` bars normalized into `[min, max]`.
    ///
    /// A flat/empty source produces bars at `min`.
    pub fn bars(&self, buckets: usize, min: f32, max: f32) -> Vec<f32> {
        if buckets == 0 {
            return Vec::new();
        }
        let raw = self.downsample(buckets);
        let peak = raw.iter().copied().fold(0.0f32, f32::max);
        if raw.is_empty() || peak <= f32::EPSILON {
            return vec![min; buckets];
        }
        raw.into_iter()
            .map(|value| min + (value / peak) * (max - min))
            .collect()
    }
}

fn parse_samples(items: &[Value]) -> Vec<u32> {
    items
        .iter()
        .filter_map(|value| {
            let amplitude = value.as_u64().or_else(|| {
                value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .map(|v| v.max(0.0).round() as u64)
            })?;
            Some(amplitude.min(u64::from(u32::MAX)) as u32)
        })
        .collect()
}

/// Generic paged collection response.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchResults<T> {
    /// Items on this page.
    pub collection: Vec<T>,
    /// Total result count reported by SoundCloud, when present.
    pub total_results: Option<u64>,
    /// Link to the next page, when present.
    pub next_href: Option<String>,
}

impl<'de, T> Deserialize<'de> for SearchResults<T>
where
    T: serde::de::DeserializeOwned,
{
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let (items, total_results, next_href) = match value {
            Value::Array(items) => (items, None, None),
            Value::Object(map) => {
                let items = match map.get("collection") {
                    Some(Value::Array(items)) => items.clone(),
                    None | Some(Value::Null) => Vec::new(),
                    Some(_) => {
                        return Err(serde::de::Error::custom("collection must be an array"));
                    }
                };
                let total_results = map.get("total_results").and_then(Value::as_u64);
                let next_href = map
                    .get("next_href")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                (items, total_results, next_href)
            }
            _ => {
                return Err(serde::de::Error::custom(
                    "search results must be an object or array",
                ));
            }
        };
        let mut collection = Vec::with_capacity(items.len());
        for item in items {
            if item.is_null() {
                continue;
            }
            collection.push(serde_json::from_value(item).map_err(serde::de::Error::custom)?);
        }
        Ok(Self {
            collection,
            total_results,
            next_href,
        })
    }
}

impl<T> Default for SearchResults<T> {
    fn default() -> Self {
        Self {
            collection: Vec::new(),
            total_results: None,
            next_href: None,
        }
    }
}

/// Parses a paged collection from either `{collection:[...]}` or a bare array.
pub fn parse_collection<T>(value: Value) -> Result<SearchResults<T>>
where
    T: serde::de::DeserializeOwned,
{
    if value.is_array() {
        let items: Vec<Option<T>> = serde_json::from_value(value)
            .map_err(|err| ApiError::InvalidResponse(format!("invalid collection: {err}")))?;
        Ok(SearchResults {
            collection: items.into_iter().flatten().collect(),
            total_results: None,
            next_href: None,
        })
    } else {
        serde_json::from_value(value)
            .map_err(|err| ApiError::InvalidResponse(format!("invalid collection: {err}")))
    }
}

/// One item from the mixed `/search` endpoint.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchItem {
    /// Track result.
    Track(Track),
    /// User/artist result.
    User(User),
    /// Playlist/album result.
    Playlist(Playlist),
}

impl<'de> Deserialize<'de> for SearchItem {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_search_item(&value).map_err(serde::de::Error::custom)
    }
}

/// Classifies a JSON search item by its `kind` field.
pub fn parse_search_item(value: &Value) -> std::result::Result<SearchItem, String> {
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "track" | "track-repost" => serde_json::from_value(value.clone())
            .map(SearchItem::Track)
            .map_err(|err| err.to_string()),
        "user" => serde_json::from_value(value.clone())
            .map(SearchItem::User)
            .map_err(|err| err.to_string()),
        "playlist" | "system-playlist" | "playlist-repost" => serde_json::from_value(value.clone())
            .map(SearchItem::Playlist)
            .map_err(|err| err.to_string()),
        _ => {
            if value.get("username").is_some() {
                serde_json::from_value(value.clone())
                    .map(SearchItem::User)
                    .map_err(|err| err.to_string())
            } else if value.get("track_count").is_some() {
                serde_json::from_value(value.clone())
                    .map(SearchItem::Playlist)
                    .map_err(|err| err.to_string())
            } else {
                serde_json::from_value(value.clone())
                    .map(SearchItem::Track)
                    .map_err(|err| err.to_string())
            }
        }
    }
}

/// Stream delivery protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamProtocol {
    /// HLS `.m3u8` adaptive stream.
    Hls,
    /// Direct progressive HTTP stream.
    Progressive,
}

impl StreamProtocol {
    /// Stable lowercase identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hls => "hls",
            Self::Progressive => "progressive",
        }
    }
}

impl fmt::Display for StreamProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Resolved stream URL and its metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    /// Playable URL.
    pub url: String,
    /// HLS or progressive delivery.
    pub protocol: StreamProtocol,
    /// Codec when it can be inferred from the API payload.
    pub codec: Option<StreamCodec>,
    /// Quality label such as `sq` or `hq`.
    pub quality: Option<String>,
    /// MIME type reported by SoundCloud.
    pub mime_type: Option<String>,
}

/// Streams offered for a track by `/tracks/{id}/streams`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Streams {
    /// HLS playlist, when offered.
    pub hls: Option<StreamInfo>,
    /// Progressive streams, typically MP3.
    pub progressive: Vec<StreamInfo>,
    /// Short preview streams, when offered.
    pub previews: Vec<StreamInfo>,
}

impl Streams {
    /// Parses a `/tracks/{id}/streams` JSON payload.
    pub fn from_value(value: &Value) -> Self {
        let mut streams = Self::default();
        if let Some(hls) = value.get("hls") {
            streams.hls = parse_stream_info(hls, StreamProtocol::Hls);
        }
        if let Some(items) = value.get("progressive").and_then(Value::as_array) {
            streams.progressive = items
                .iter()
                .filter_map(|item| parse_stream_info(item, StreamProtocol::Progressive))
                .collect();
        }
        if let Some(items) = value.get("previews").and_then(Value::as_array) {
            streams.previews = items
                .iter()
                .filter_map(|item| parse_stream_info(item, StreamProtocol::Progressive))
                .collect();
        }
        // Older payloads expose transcodings under `media.transcodings`.
        if streams.hls.is_none() && streams.progressive.is_empty() {
            let transcodings = value
                .get("media")
                .and_then(|media| media.get("transcodings"))
                .or_else(|| value.get("transcodings"))
                .and_then(Value::as_array);
            if let Some(items) = transcodings {
                for item in items {
                    let protocol = item
                        .get("format")
                        .and_then(|format| format.get("protocol"))
                        .and_then(Value::as_str);
                    let protocol = if protocol == Some("hls") {
                        StreamProtocol::Hls
                    } else {
                        StreamProtocol::Progressive
                    };
                    if let Some(info) = parse_stream_info(item, protocol) {
                        if protocol == StreamProtocol::Hls {
                            if streams.hls.is_none() {
                                streams.hls = Some(info);
                            }
                        } else {
                            streams.progressive.push(info);
                        }
                    }
                }
            }
        }
        streams
    }

    /// Picks the best stream for the preferred codec.
    ///
    /// For [`StreamCodec::Mp3`] a progressive MP3 is preferred, then HLS.
    /// For [`StreamCodec::Opus`] a progressive Opus stream is preferred, then
    /// HLS, then any progressive stream (SoundCloud often only serves MP3).
    pub fn select(&self, codec: StreamCodec) -> Option<&StreamInfo> {
        let matches_codec = |stream: &&StreamInfo| stream.codec == Some(codec);
        match codec {
            StreamCodec::Mp3 => {
                if let Some(stream) = self.progressive.iter().find(matches_codec) {
                    return Some(stream);
                }
                if let Some(stream) = self.progressive.first() {
                    return Some(stream);
                }
                if let Some(stream) = self.hls.as_ref() {
                    return Some(stream);
                }
            }
            StreamCodec::Opus => {
                if let Some(stream) = self.progressive.iter().find(matches_codec) {
                    return Some(stream);
                }
                if let Some(stream) = self.hls.as_ref() {
                    return Some(stream);
                }
                if let Some(stream) = self.progressive.first() {
                    return Some(stream);
                }
            }
        }
        self.previews.first()
    }
}

fn parse_stream_info(value: &Value, fallback_protocol: StreamProtocol) -> Option<StreamInfo> {
    let url = value.get("url").and_then(Value::as_str)?.to_owned();
    let format = value.get("format");
    let protocol = format
        .and_then(|fmt| fmt.get("protocol"))
        .and_then(Value::as_str)
        .or_else(|| value.get("protocol").and_then(Value::as_str))
        .map(|proto| {
            if proto.eq_ignore_ascii_case("hls") {
                StreamProtocol::Hls
            } else {
                StreamProtocol::Progressive
            }
        })
        .unwrap_or(fallback_protocol);
    let quality = value
        .get("quality")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mime_type = format
        .and_then(|fmt| fmt.get("mime_type"))
        .and_then(Value::as_str)
        .or_else(|| value.get("mime_type").and_then(Value::as_str))
        .map(str::to_owned);
    let codec = infer_codec(mime_type.as_deref(), &url, protocol);
    Some(StreamInfo {
        url,
        protocol,
        codec,
        quality,
        mime_type,
    })
}

fn infer_codec(
    mime_type: Option<&str>,
    url: &str,
    protocol: StreamProtocol,
) -> Option<StreamCodec> {
    let haystack = format!("{} {}", mime_type.unwrap_or(""), url).to_ascii_lowercase();
    if haystack.contains("opus") {
        Some(StreamCodec::Opus)
    } else if haystack.contains("mpeg")
        || haystack.contains("mp3")
        || protocol == StreamProtocol::Progressive
    {
        Some(StreamCodec::Mp3)
    } else {
        None
    }
}

/// One section of the `/charts` response.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartSection {
    /// Genre URN from the response.
    pub genre: Option<String>,
    /// Chart kind (for example `trending`).
    pub kind: Option<String>,
    /// Last update timestamp reported by SoundCloud.
    pub last_updated: Option<String>,
    /// Tracks in this section.
    pub tracks: Vec<Track>,
    /// Playlists in this section.
    pub playlists: Vec<Playlist>,
}

/// Aggregated chart payload.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Charts {
    /// Individual chart sections.
    pub sections: Vec<ChartSection>,
    /// All tracks across sections.
    pub tracks: Vec<Track>,
    /// All playlists across sections.
    pub playlists: Vec<Playlist>,
}

/// Parses `/charts` responses (nested chart sections or a flat collection).
pub fn parse_charts(value: &Value) -> Charts {
    let mut charts = Charts::default();
    let items = value
        .get("collection")
        .and_then(Value::as_array)
        .or_else(|| value.as_array());
    let Some(items) = items else {
        return charts;
    };
    for item in items {
        if let Some(sections) = item.get("charts").and_then(Value::as_array) {
            for chart in sections {
                let mut section = ChartSection {
                    genre: chart
                        .get("genre")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    kind: chart.get("kind").and_then(Value::as_str).map(str::to_owned),
                    last_updated: chart
                        .get("last_updated")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    ..ChartSection::default()
                };
                if let Some(collection) = chart.get("collection").and_then(Value::as_array) {
                    for entry in collection {
                        push_chart_item(entry, &mut section.tracks, &mut section.playlists);
                    }
                }
                charts.tracks.extend(section.tracks.iter().cloned());
                charts.playlists.extend(section.playlists.iter().cloned());
                charts.sections.push(section);
            }
        } else {
            let before_tracks = charts.tracks.len();
            let before_playlists = charts.playlists.len();
            push_chart_item(item, &mut charts.tracks, &mut charts.playlists);
            if charts.tracks.len() > before_tracks || charts.playlists.len() > before_playlists {
                let tracks = charts.tracks[before_tracks..].to_vec();
                let playlists = charts.playlists[before_playlists..].to_vec();
                charts.sections.push(ChartSection {
                    tracks,
                    playlists,
                    ..ChartSection::default()
                });
            }
        }
    }
    charts
}

fn push_chart_item(item: &Value, tracks: &mut Vec<Track>, playlists: &mut Vec<Playlist>) {
    // SoundCloud `/charts` wraps items as `{"track": {...}, "score": ...}` or `{"playlist": {...}}`.
    if let Some(track_val) = item.get("track") {
        if let Ok(track) = serde_json::from_value::<Track>(track_val.clone()) {
            tracks.push(track);
        }
        return;
    }
    if let Some(pl_val) = item.get("playlist") {
        if let Ok(playlist) = serde_json::from_value::<Playlist>(pl_val.clone()) {
            playlists.push(playlist);
        }
        return;
    }
    let kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "track" => {
            if let Ok(track) = serde_json::from_value::<Track>(item.clone()) {
                tracks.push(track);
            }
        }
        "playlist" | "system-playlist" => {
            if let Ok(playlist) = serde_json::from_value::<Playlist>(item.clone()) {
                playlists.push(playlist);
            }
        }
        "user" => {}
        _ => {
            if item.get("duration").is_some()
                && let Ok(track) = serde_json::from_value::<Track>(item.clone())
            {
                tracks.push(track);
            } else if item.get("track_count").is_some()
                && let Ok(playlist) = serde_json::from_value::<Playlist>(item.clone())
            {
                playlists.push(playlist);
            }
        }
    }
}

/// Origin object inside a feed activity.
#[derive(Debug, Clone, PartialEq)]
pub enum FeedOrigin {
    /// Uploaded/reposted track.
    Track(Track),
    /// Posted playlist.
    Playlist(Playlist),
}

/// One item from the authenticated `/me/feed` stream.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedItem {
    /// Activity timestamp from SoundCloud.
    pub created_at: Option<String>,
    /// Activity type such as `track-repost`.
    pub activity_type: Option<String>,
    /// User who performed the activity, when present.
    pub user: Option<User>,
    /// The track or playlist referenced by the activity.
    pub origin: Option<FeedOrigin>,
}

impl FeedItem {
    /// Returns the referenced track, if this is a track activity.
    pub fn track(&self) -> Option<&Track> {
        match &self.origin {
            Some(FeedOrigin::Track(track)) => Some(track),
            _ => None,
        }
    }

    /// Returns the referenced playlist, if this is a playlist activity.
    pub fn playlist(&self) -> Option<&Playlist> {
        match &self.origin {
            Some(FeedOrigin::Playlist(playlist)) => Some(playlist),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for FeedItem {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_feed_item(&value).map_err(serde::de::Error::custom)
    }
}

/// Parses one feed activity object.
pub fn parse_feed_item(value: &Value) -> std::result::Result<FeedItem, String> {
    let user = value
        .get("user")
        .cloned()
        .map(serde_json::from_value::<User>)
        .transpose()
        .map_err(|err| err.to_string())?;
    let origin = value.get("origin").and_then(parse_feed_origin);
    Ok(FeedItem {
        created_at: value
            .get("created_at")
            .and_then(Value::as_str)
            .map(str::to_owned),
        activity_type: value
            .get("type")
            .and_then(Value::as_str)
            .or_else(|| value.get("kind").and_then(Value::as_str))
            .map(str::to_owned),
        user,
        origin,
    })
}

fn parse_feed_origin(value: &Value) -> Option<FeedOrigin> {
    if value.is_null() {
        return None;
    }
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "track" => serde_json::from_value::<Track>(value.clone())
            .ok()
            .map(FeedOrigin::Track),
        "playlist" | "system-playlist" => serde_json::from_value::<Playlist>(value.clone())
            .ok()
            .map(FeedOrigin::Playlist),
        _ => {
            if value.get("duration").is_some() {
                serde_json::from_value::<Track>(value.clone())
                    .ok()
                    .map(FeedOrigin::Track)
            } else if value.get("track_count").is_some() {
                serde_json::from_value::<Playlist>(value.clone())
                    .ok()
                    .map(FeedOrigin::Playlist)
            } else {
                None
            }
        }
    }
}

/// Result of resolving a SoundCloud web URL (`/resolve`).
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedResource {
    /// Resolved track.
    Track(Track),
    /// Resolved user/artist.
    User(User),
    /// Resolved playlist/album.
    Playlist(Playlist),
}

impl ResolvedResource {
    /// Parses a `/resolve` JSON value.
    pub fn from_value(value: &Value) -> Result<Self> {
        parse_resolved(value)
    }

    /// Parses a `/resolve` JSON string.
    pub fn from_json_str(text: &str) -> Result<Self> {
        let value: Value = serde_json::from_str(text)
            .map_err(|err| ApiError::InvalidResponse(format!("malformed JSON: {err}")))?;
        Self::from_value(&value)
    }
}

/// Parses a `/resolve` response by `kind`.
pub fn parse_resolved(value: &Value) -> Result<ResolvedResource> {
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "playlist" | "system-playlist" | "playlist-repost" => serde_json::from_value(value.clone())
            .map(ResolvedResource::Playlist)
            .map_err(|err| ApiError::InvalidResponse(format!("invalid playlist: {err}"))),
        "user" => serde_json::from_value(value.clone())
            .map(ResolvedResource::User)
            .map_err(|err| ApiError::InvalidResponse(format!("invalid user: {err}"))),
        _ => {
            if value.get("username").is_some() && value.get("duration").is_none() {
                return serde_json::from_value(value.clone())
                    .map(ResolvedResource::User)
                    .map_err(|err| ApiError::InvalidResponse(format!("invalid user: {err}")));
            }
            serde_json::from_value(value.clone())
                .map(ResolvedResource::Track)
                .map_err(|err| ApiError::InvalidResponse(format!("invalid track: {err}")))
        }
    }
}

/// Compatibility alias matching the public SoundCloud API model names.
pub type ApiCollection<T> = SearchResults<T>;
pub type ApiResolved = ResolvedResource;
pub type ApiTrack = Track;
pub type ApiComment = Comment;
pub type ApiPlaylist = Playlist;
pub type ApiWaveform = Waveform;
pub type ApiUser = User;
pub type ApiTranscoding = Transcoding;
pub type ApiTrackMedia = TrackMedia;
pub type ApiTranscodingFormat = TranscodingFormat;

/// Response of a stream/transcoding resolve call (`{ "url": "..." }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ApiStreamUrl {
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub url: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub quality: Option<String>,
}

/// One activity entry returned by `/me/feed` or stream endpoints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApiStreamEntry {
    #[serde(rename = "type", default, deserialize_with = "de_string_or_default")]
    pub activity_type: String,
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default)]
    pub playlist: Option<Playlist>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// One track entry in a likes collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApiLikeEntry {
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// One listening-history entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApiPlayHistoryItem {
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub played_at: Option<String>,
}

/// Collection wrapper of selection items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApiSelectionItems {
    #[serde(default, deserialize_with = "de_filtered_vec")]
    pub collection: Vec<ApiSelectionItem>,
}

/// One playlist/station item inside a selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApiSelectionItem {
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub urn: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub calculated_artwork_url: Option<String>,
    #[serde(default, deserialize_with = "de_filtered_vec")]
    pub tracks: Vec<Track>,
}

/// Curated selection (for example `soundcloud:selections:daily`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApiSelection {
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub urn: String,
    #[serde(default, deserialize_with = "de_string_or_default")]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "de_default_or_none")]
    pub items: ApiSelectionItems,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const TRACK: &str = include_str!("../tests/fixtures/track.json");
    const USER: &str = include_str!("../tests/fixtures/user.json");
    const PLAYLIST: &str = include_str!("../tests/fixtures/playlist.json");
    const COMMENTS: &str = include_str!("../tests/fixtures/comments.json");
    const WAVEFORM: &str = include_str!("../tests/fixtures/waveform.json");
    const SEARCH_TRACKS: &str = include_str!("../tests/fixtures/search_tracks.json");
    const SEARCH_ALL: &str = include_str!("../tests/fixtures/search_all.json");
    const FEED: &str = include_str!("../tests/fixtures/feed.json");
    const CHARTS: &str = include_str!("../tests/fixtures/charts.json");
    const STREAMS: &str = include_str!("../tests/fixtures/streams.json");

    #[test]
    fn parses_track_fixture_and_helpers() {
        let track: Track = serde_json::from_str(TRACK).expect("track fixture parses");
        assert_eq!(track.id, 42);
        assert_eq!(track.track_id(), TrackId(42));
        assert_eq!(track.title, "Midnight Signal (Edit)");
        assert_eq!(track.duration_secs(), 258);
        assert!(track.is_playable());
        assert_eq!(track.artist_name(), "kaito.fm");
        assert_eq!(
            track.best_artwork_url().as_deref(),
            Some("https://i1.sndcdn.com/artworks-abc-t500x500.jpg")
        );
    }

    #[test]
    fn parses_user_and_playlist_fixtures() {
        let user: User = serde_json::from_str(USER).expect("user fixture parses");
        assert_eq!(user.id, 7);
        assert!(user.verified);
        assert_eq!(
            user.best_avatar_url().as_deref(),
            Some("https://i1.sndcdn.com/avatars-7-t500x500.jpg")
        );

        let playlist: Playlist = serde_json::from_str(PLAYLIST).expect("playlist fixture parses");
        assert_eq!(
            playlist.id.as_ref().and_then(Value::as_u64),
            Some(900),
            "playlist id stays flexible (numeric or string)"
        );
        assert_eq!(playlist.track_count, 2);
        assert_eq!(playlist.tracks.len(), 2);
        assert_eq!(playlist.tracks[0].id, 42);
        assert_eq!(playlist.tracks[0].duration, 258_000);
    }

    #[test]
    fn parses_comments_fixture() {
        let page: SearchResults<Comment> =
            serde_json::from_str(COMMENTS).expect("comments fixture parses");
        assert_eq!(page.collection.len(), 3);
        assert_eq!(page.total_results, Some(3));
        assert_eq!(page.collection[0].timestamp_secs(), 42);
    }

    #[test]
    fn parses_waveform_and_downsample() {
        let waveform: Waveform = serde_json::from_str(WAVEFORM).expect("waveform fixture parses");
        assert_eq!(waveform.width, 1400);
        assert_eq!(waveform.samples.len(), 8);
        assert_eq!(
            waveform.downsample(4),
            vec![25.0, 75.0, 100.0, 90.0],
            "each bucket keeps its peak"
        );
        let bars = waveform.bars(4, 0.1, 0.9);
        assert_eq!(bars.len(), 4);
        assert!(bars.iter().all(|v| (0.1..=0.9).contains(v)));
        assert!(waveform.downsample(0).is_empty());
    }

    #[test]
    fn waveform_accepts_bare_array_and_clamps_negative_values() {
        let waveform: Waveform =
            serde_json::from_str("[-1, 0.2, null, 2.5, 0.5]").expect("array parses");
        assert_eq!(waveform.samples, vec![0, 0, 3, 1]);
        assert!(Waveform::default().bars(3, 0.1, 0.9) == vec![0.1; 3]);
    }

    #[test]
    fn search_tracks_tolerates_nulls() {
        let page: SearchResults<Track> =
            serde_json::from_str(SEARCH_TRACKS).expect("search fixture parses");
        assert_eq!(page.collection.len(), 2);
        assert_eq!(page.total_results, Some(2));
        assert!(page.next_href.is_some());
        let second = &page.collection[1];
        assert_eq!(second.title, "Null Heavy");
        assert_eq!(second.likes_count, None);
        assert_eq!(second.playback_count, None);
        assert!(!second.downloadable);
        assert_eq!(second.user.id, 0);
    }

    #[test]
    fn parse_collection_accepts_bare_array() {
        let page: SearchResults<Comment> = parse_collection(json!([
            {"id": 1, "body": "hi", "timestamp": null},
            null
        ]))
        .expect("array collection parses");
        assert_eq!(page.collection.len(), 1);
        assert_eq!(page.collection[0].body, "hi");
        assert_eq!(page.collection[0].timestamp, 0);
    }

    #[test]
    fn parses_mixed_search_items() {
        let page: SearchResults<SearchItem> =
            serde_json::from_str(SEARCH_ALL).expect("mixed search parses");
        assert_eq!(page.collection.len(), 3);
        assert!(matches!(page.collection[0], SearchItem::Track(_)));
        assert!(matches!(page.collection[1], SearchItem::User(_)));
        assert!(matches!(page.collection[2], SearchItem::Playlist(_)));
    }

    #[test]
    fn parses_feed_activities() {
        let page: SearchResults<FeedItem> = serde_json::from_str(FEED).expect("feed parses");
        assert_eq!(page.collection.len(), 2);
        assert_eq!(
            page.collection[0].activity_type.as_deref(),
            Some("track-repost")
        );
        assert_eq!(page.collection[0].track().map(|t| t.id), Some(42));
        assert_eq!(
            page.collection[1]
                .playlist()
                .and_then(|p| p.id.as_ref())
                .and_then(Value::as_u64),
            Some(900)
        );
        assert!(page.collection[1].user.is_some());
    }

    #[test]
    fn parses_nested_and_flat_charts() {
        let charts = parse_charts(&serde_json::from_str(CHARTS).expect("charts json"));
        assert_eq!(charts.sections.len(), 1);
        assert_eq!(charts.tracks.len(), 2);
        assert_eq!(
            charts.sections[0].genre.as_deref(),
            Some("soundcloud:genres:electronic")
        );
        assert_eq!(charts.tracks[0].id, 42);

        let flat = parse_charts(&json!({
            "collection": [
                {"kind": "track", "id": 1, "title": "A", "duration": 1000},
                {"kind": "playlist", "id": 2, "title": "P", "duration": 2000, "track_count": 1}
            ]
        }));
        assert_eq!(flat.tracks.len(), 1);
        assert_eq!(flat.playlists.len(), 1);
        assert_eq!(flat.sections.len(), 2);

        let wrapped = parse_charts(&json!({
            "collection": [{ "track": { "id": 77, "kind": "track", "title": "Wrapped", "duration": 1000, "media": { "transcodings": [{ "url": "https://api-v2.soundcloud.com/media/1", "preset": "mp3_0_1", "format": { "protocol": "hls", "mime_type": "audio/mpeg" } }] } } }]
        }));
        assert_eq!(wrapped.tracks.len(), 1);
        assert_eq!(wrapped.tracks[0].id, 77);
        assert!(wrapped.tracks[0].is_playable());

        let stub: Track =
            serde_json::from_value(json!({ "id": 99, "kind": "track", "policy": "ALLOW" }))
                .expect("stub track parses");
        assert!(
            !stub.is_playable(),
            "stub tracks without media must trigger hydration"
        );
    }

    #[test]
    fn parses_streams_and_selects_by_codec() {
        let value: Value = serde_json::from_str(STREAMS).expect("streams json");
        let streams = Streams::from_value(&value);
        assert!(streams.hls.is_some());
        assert_eq!(streams.progressive.len(), 2);
        assert_eq!(streams.previews.len(), 1);

        let mp3 = streams.select(StreamCodec::Mp3).expect("mp3 stream");
        assert_eq!(mp3.protocol, StreamProtocol::Progressive);
        assert_eq!(mp3.codec, Some(StreamCodec::Mp3));
        assert!(mp3.url.ends_with(".128.mp3"));

        let opus = streams.select(StreamCodec::Opus).expect("fallback stream");
        assert_eq!(opus.protocol, StreamProtocol::Hls);
    }

    #[test]
    fn parses_legacy_transcodings() {
        let streams = Streams::from_value(&json!({
            "media": {
                "transcodings": [
                    {
                        "url": "https://api.test/transcoding/1",
                        "format": {"protocol": "hls", "mime_type": "audio/mpeg"},
                        "quality": "sq"
                    },
                    {
                        "url": "https://api.test/transcoding/2",
                        "format": {"protocol": "progressive", "mime_type": "audio/ogg; codecs=\"opus\""},
                        "quality": "sq"
                    }
                ]
            }
        }));
        assert_eq!(
            streams.hls.as_ref().map(|s| s.codec),
            Some(Some(StreamCodec::Mp3))
        );
        assert_eq!(streams.progressive.len(), 1);
        assert_eq!(streams.progressive[0].codec, Some(StreamCodec::Opus));
    }

    #[test]
    fn parses_resolved_resources() {
        let track = parse_resolved(&json!({"kind": "track", "id": 42, "title": "T"})).unwrap();
        assert!(matches!(track, ResolvedResource::Track(t) if t.id == 42));
        let playlist =
            parse_resolved(&json!({"kind": "playlist", "id": 900, "title": "P"})).unwrap();
        assert!(
            matches!(playlist, ResolvedResource::Playlist(p) if p.id.as_ref().and_then(Value::as_u64) == Some(900))
        );
        let user = parse_resolved(&json!({"kind": "user", "id": 7, "username": "mira"})).unwrap();
        assert!(matches!(user, ResolvedResource::User(u) if u.id == 7 && u.username == "mira"));
        let from_str =
            ResolvedResource::from_json_str(r#"{"kind":"user","id":8,"username":"dima.rs"}"#)
                .unwrap();
        assert!(matches!(from_str, ResolvedResource::User(u) if u.id == 8));
    }

    #[test]
    fn parses_flexible_playlist_ids_selection_stubs_and_banner_urls() {
        let numeric: Playlist =
            serde_json::from_str(r#"{"id": 12, "title": "Numeric", "track_count": 1}"#).unwrap();
        assert_eq!(numeric.id.as_ref().and_then(Value::as_u64), Some(12));
        let urn: Playlist = serde_json::from_str(
            r#"{"id":"soundcloud:system-playlists:trending-by-genre:trap","title":"Mix","calculated_artwork_url":"https://i1.sndcdn.com/art-large.jpg"}"#,
        )
        .unwrap();
        assert_eq!(
            urn.id.as_ref().and_then(Value::as_str),
            Some("soundcloud:system-playlists:trending-by-genre:trap")
        );
        assert_eq!(
            urn.calculated_artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/art-large.jpg")
        );

        let selection: ApiSelection = serde_json::from_str(
            r#"{
              "urn":"soundcloud:selections:daily",
              "title":"Mixed for you",
              "items":{"collection":[{
                "id":"soundcloud:system-playlists:trending-by-genre:trap",
                "urn":"soundcloud:system-playlists:trending-by-genre:trap",
                "title":"Trap Mix",
                "description":"fresh",
                "artwork_url":"https://i1.sndcdn.com/art-large.jpg",
                "calculated_artwork_url":"https://i1.sndcdn.com/calc-large.jpg",
                "tracks":[{"id":5,"title":"Stub","policy":"ALLOW"}]
              }]}
            }"#,
        )
        .unwrap();
        let item = &selection.items.collection[0];
        assert_eq!(
            item.id.as_ref().and_then(Value::as_str),
            Some("soundcloud:system-playlists:trending-by-genre:trap")
        );
        assert_eq!(item.title.as_deref(), Some("Trap Mix"));
        assert_eq!(item.tracks.len(), 1);

        let user: User = serde_json::from_str(
            r#"{"id":1,"username":"a","followers_count":10,"track_count":3,"banner_url":"https://i1.sndcdn.com/banner.jpg"}"#,
        )
        .unwrap();
        assert_eq!(user.followers_count, Some(10));
        assert_eq!(user.track_count, Some(3));
        assert_eq!(user.banner_url(), Some("https://i1.sndcdn.com/banner.jpg"));

        let visual: User = serde_json::from_str(
            r#"{"id":2,"username":"b","visuals":{"visuals":[{"kind":"user-banner","url":"https://i1.sndcdn.com/visual-banner.jpg"}]}}"#,
        )
        .unwrap();
        assert_eq!(
            visual.banner_url(),
            Some("https://i1.sndcdn.com/visual-banner.jpg")
        );
        let v2_visual: User = serde_json::from_str(
            r#"{"id":3,"username":"c","visuals":{"enabled":true,"visuals":[{"urn":"soundcloud:visuals:1","visual_url":"https://i1.sndcdn.com/visuals-0001-original.jpg"}]}}"#,
        )
        .unwrap();
        assert_eq!(
            v2_visual.banner_url(),
            Some("https://i1.sndcdn.com/visuals-0001-original.jpg")
        );
        let disabled: User = serde_json::from_str(
            r#"{"id":4,"username":"d","visuals":{"enabled":false,"visuals":[{"visual_url":"https://i1.sndcdn.com/hidden.jpg"}]}}"#,
        )
        .unwrap();
        assert_eq!(disabled.banner_url(), None);
    }

    #[test]
    fn upgrades_artwork_only_for_known_size_suffixes() {
        assert_eq!(
            upgrade_artwork_url("https://i1.sndcdn.com/artworks-x-large.jpg", "t500x500"),
            "https://i1.sndcdn.com/artworks-x-t500x500.jpg"
        );
        assert_eq!(
            upgrade_artwork_url("https://i1.sndcdn.com/artworks-x-t500x500.jpg", "t500x500"),
            "https://i1.sndcdn.com/artworks-x-t500x500.jpg"
        );
    }
}

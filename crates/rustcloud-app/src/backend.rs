//! Background worker integrating Tokio, `rustcloud-api`, SQLite WAL, disk cache, and OS Keyring.
//!
//! Invariant: the Rune UI thread never performs network, disk, SQLite, or Keyring I/O directly.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use rune::Waker;
use rustcloud_api::{
    ApiComment, ApiPlaylist, ApiResolved, ApiTrack, ApiUser, DEFAULT_BASE_URL, SoundCloudClient,
    upgrade_artwork_url,
};
use rustcloud_audio::{AudioEngine, EqPreset, FFT_BANDS, HlsSegmentStream};
use rustcloud_core::{
    DEMO_COMMENTS, DEMO_TRACKS, Genre, LyricLine, LyricsDoc, StreamCodec, TrackId, WaveMood,
    WaveformStyle, parse_lrc, parse_whisper_line,
};
use rustcloud_storage::{
    CacheKind, DEFAULT_CACHE_LIMIT_BYTES, Database, DiskCache, KeyringStore, OfflineDownload,
    OfflineStatus, SecretStore, TrackRecord,
};

use crate::logger;

const SETTING_DARK: &str = "theme_dark";
const SETTING_WAVEFORM: &str = "waveform_style";
const SETTING_CODEC: &str = "stream_codec";
const SETTING_ECO: &str = "eco_background";
const SETTING_EQ: &str = "eq_preset";
const SETTING_EQ_GAINS: &str = "eq_custom_gains";
const SETTING_DISLIKED: &str = "disliked_track_ids";
const SETTING_AUDIO_DEVICE: &str = "audio_output_device";
const SETTING_LOCAL_PLAYLISTS: &str = "local_playlists";
const SETTING_LOCAL_PLAYLIST_TRACKS: &str = "local_playlist_tracks";
const SETTING_LOCAL_LIKED_IDS: &str = "local_liked_track_ids";
const SETTING_LOCAL_FOLLOWED_IDS: &str = "local_followed_artist_ids";
const SETTING_RESUME_POSITIONS: &str = "long_track_resume_positions";
const SETTING_ONBOARDING_DONE: &str = "onboarding_done";
const WHISPER_RELEASE_API: &str =
    "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=10";
const SHERPA_RELEASE_API: &str =
    "https://api.github.com/repos/k2-fsa/sherpa-onnx/releases?per_page=10";
const GIGAAM_MODEL_FILE: &str = "gigaam_v3_e2e_ctc_int8.onnx";
const GIGAAM_TOKENS_FILE: &str = "gigaam_v3_e2e_ctc_tokens.txt";
const GIGAAM_TOKENS_URL: &str = "https://huggingface.co/Smirnov75/GigaAM-v3-sherpa-onnx/resolve/main/gigaam_v3_e2e_ctc_tokens.txt";
const VOCAL_SEP_MODEL_FILE: &str = "UVR_MDXNET_1_9703.onnx";
const VOCAL_SEP_MODEL_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/source-separation-models/UVR_MDXNET_1_9703.onnx";
const UPDATE_RELEASE_API: &str =
    "https://api.github.com/repos/rustcloud-app/RustCloud/releases/latest";
const ROLES_URL: &str = "https://raw.githubusercontent.com/rustcloud-app/roles/main/roles.json";
const SETTING_ROLES_JSON: &str = "community_roles_json";
const SETTING_ROLES_FETCHED_AT: &str = "community_roles_fetched_at";
const ROLES_TTL_SECS: i64 = 24 * 60 * 60;

/// Available GitHub release metadata for the in-app OTA updater.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub body: String,
    pub zip_url: String,
    pub sha256_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhisperModel {
    Base,
    Small,
    Turbo,
    GigaAmV3,
}

impl WhisperModel {
    pub fn filename(self) -> &'static str {
        match self {
            Self::Base => "ggml-base.bin",
            Self::Small => "ggml-small.bin",
            Self::Turbo => "ggml-large-v3-turbo-q5_0.bin",
            Self::GigaAmV3 => GIGAAM_MODEL_FILE,
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Self::Base => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
            Self::Small => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin"
            }
            Self::Turbo => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin"
            }
            Self::GigaAmV3 => {
                "https://huggingface.co/Smirnov75/GigaAM-v3-sherpa-onnx/resolve/main/gigaam_v3_e2e_ctc_int8.onnx"
            }
        }
    }
}
/// Reserved ID range for locally persisted playlists so they never collide with SoundCloud IDs.
pub const LOCAL_PLAYLIST_ID_BASE: u64 = 9_000_000_000_000;
const FFT_POLL_INTERVAL: Duration = Duration::from_millis(33); // ~30 Hz cuts UI/FFT CPU in half.
// Public guest client_id (not a secret); oauth_token ALWAYS lives exclusively in OS Keyring.
const SETTING_CLIENT_ID: &str = "client_id";

const COMMENT_COLORS: [u32; 5] = [0x5B6EE1, 0xFF5500, 0x2D8A7E, 0x9C5E26, 0x8A3F5B];
const ART_FALLBACK_COLORS: [u32; 6] = [0x9E3608, 0x3C4654, 0x87531E, 0x236358, 0x7D3C5C, 0x3A4985];

/// Owned UI-friendly track view model mapped from either demo fixtures or live API payloads.
#[derive(Debug, Clone)]
pub struct UiTrack {
    pub id: u64,
    pub rank: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<u64>,
    pub genre: Genre,
    pub duration_sec: u32,
    pub plays: String,
    pub likes: String,
    pub art_hex: u32,
    pub liked: bool,
    pub offline: bool,
    pub snipped: bool,
    pub is_hls: bool,
    pub transcoding_url: Option<String>,
    pub transcoding_ext: Option<String>,
    pub artwork_url: Option<String>,
    pub waveform_url: Option<String>,
    pub permalink_url: Option<String>,
}

/// Owned UI-friendly playlist view model mapped from `/me/playlists`.
#[derive(Debug, Clone)]
pub struct UiPlaylist {
    pub id: Option<u64>,
    pub title: String,
    pub track_count: u32,
    pub color_hex: u32,
    pub artwork_url: Option<String>,
    pub tracks: Vec<UiTrack>,
}

/// Owned UI-friendly personalized Home mix card mapped from `/mixed-selections`.
#[derive(Debug, Clone)]
pub struct UiMix {
    pub tag: String,
    pub title: String,
    pub subtitle: String,
    pub owner_id: Option<u64>,
    pub bg_hex: u32,
    pub accent_hex: u32,
    pub artwork_url: Option<String>,
    pub first_track: Option<UiTrack>,
    pub tracks: Vec<UiTrack>,
}

/// Owned UI-friendly artist profile matching Stage A (`A1`).
#[derive(Debug, Clone, Default)]
pub struct UiArtist {
    pub id: u64,
    pub username: String,
    pub city: Option<String>,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub followers: u64,
    pub track_count: u64,
    pub accent_hex: u32,
    pub tracks: Vec<UiTrack>,
    pub popular_tracks: Vec<UiTrack>,
    pub playlists: Vec<UiPlaylist>,
    pub loading: bool,
}

/// Resolved SoundCloud URL payload shown inside the `Ctrl+K` preview card (`A3`).
#[derive(Debug, Clone)]
pub enum UiResolved {
    Track(Box<UiTrack>),
    Artist(Box<UiArtist>),
    Playlist(Box<UiMix>),
}

/// Signed-in user profile shown in the sidebar profile card and topbar avatar.
#[derive(Debug, Clone, Default)]
pub struct UiProfile {
    pub id: u64,
    pub username: String,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub followers: u64,
    pub tracks_count: u64,
}

/// Disk storage breakdown shown on the Telegram-style Storage & Cache screen (`B5`).
#[derive(Debug, Clone, Copy, Default)]
pub struct StorageStats {
    pub covers_bytes: u64,
    pub offline_bytes: u64,
    pub db_bytes: u64,
    pub max_bytes: u64,
}

impl StorageStats {
    pub fn total_bytes(&self) -> u64 {
        self.covers_bytes
            .saturating_add(self.offline_bytes)
            .saturating_add(self.db_bytes)
    }
}

/// Owned UI-friendly timed comment pinned along the track waveform.
#[derive(Debug, Clone)]
pub struct UiComment {
    pub timestamp_sec: u32,
    pub author: String,
    pub initial: String,
    pub color_hex: u32,
    pub avatar_url: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveStatus {
    OfflineDemo,
    Connecting,
    Live,
    Error(String),
}

impl LiveStatus {
    pub fn label(&self) -> String {
        match self {
            Self::OfflineDemo => "Демо-каталог (офлайн)".to_owned(),
            Self::Connecting => "Подключение к SoundCloud...".to_owned(),
            Self::Live => "Онлайн · SoundCloud API v2".to_owned(),
            Self::Error(msg) => format!("Офлайн · {msg}"),
        }
    }
}

#[derive(Debug)]
pub enum BackendCmd {
    Bootstrap,
    LoadTrending {
        req_id: u64,
        genre: Genre,
    },
    Search {
        req_id: u64,
        query: String,
    },
    LoadTrackDetails {
        req_id: u64,
        track_id: u64,
        waveform_url: Option<String>,
    },
    LoadFeedMore {
        req_id: u64,
        seed_track_id: u64,
    },
    PlayFeedPreview {
        track_id: u64,
        transcoding_url: Option<String>,
        ext: String,
        is_hls: bool,
        duration_sec: u32,
        start_ratio: f32,
        waveform_url: Option<String>,
    },
    SeekFeedPreview(f32),
    ToggleFeedPreview,
    StopFeedPreview,
    LoadArtwork {
        url: String,
    },
    PrefetchHead {
        track_id: u64,
        transcoding_url: Option<String>,
        ext: String,
        is_hls: bool,
    },
    SaveDisliked(Vec<u64>),
    SetOutputDevice(Option<String>),
    ConnectOAuth {
        token: String,
    },
    ConnectOAuthFromClipboard,
    StartWebViewLogin,
    OpenSystemBrowserSignin,
    DisconnectOAuth,
    SaveDark(bool),
    CompleteOnboarding,
    SaveWaveform(WaveformStyle),
    SaveCodec(StreamCodec),
    SaveEco(bool),
    SetRuntimeEco(bool),
    SetEqPreset(EqPreset),
    SetEqGains([f32; 10]),
    SetPlaying(bool),
    SetVolume(f32),
    PlayTrack {
        track_id: u64,
        transcoding_url: Option<String>,
        ext: String,
        is_hls: bool,
        duration_sec: u32,
    },
    Seek(f32),
    StartWave {
        mood: WaveMood,
        seed_track_id: Option<u64>,
    },
    ToggleOffline(Box<UiTrack>),
    SetLiked {
        track: Box<UiTrack>,
        liked: bool,
    },
    CreatePlaylist {
        title: String,
        description: String,
    },
    ToggleTrackInPlaylist {
        playlist_id: u64,
        track: Box<UiTrack>,
        add: bool,
    },
    RefreshQueueFromSeed {
        track_id: u64,
    },
    LoadStorageStats,
    ClearStorage {
        covers: bool,
        offline: bool,
    },
    SetCacheLimit {
        max_bytes: u64,
    },
    LoadPlaylist {
        playlist_id: u64,
    },
    LoadArtist {
        req_id: u64,
        user_id: u64,
    },
    ResolveUrl {
        req_id: u64,
        url: String,
    },
    FetchLyrics {
        track_id: u64,
        artist: String,
        title: String,
        duration_sec: u32,
        community_sync: bool,
    },
    ResetLyricsToLrclib {
        track_id: u64,
        artist: String,
        title: String,
        duration_sec: u32,
    },
    StartTranscribe {
        track_id: u64,
        duration_sec: u32,
        lang: String,
        align_plain: Option<LyricsDoc>,
        use_gigaam: bool,
        use_vocal_sep: bool,
    },
    ExportLyrics {
        artist: String,
        title: String,
        raw_lrc: String,
    },
    ImportLyrics {
        track_id: u64,
        artist: String,
        title: String,
        duration_sec: u32,
    },
    DeleteOfflineTrack(u64),
    CopyToClipboard(String),
    OpenExternalUrl(String),
    SaveResumePositions(std::collections::HashMap<u64, f32>),
    CancelTranscribe,
    HydrateLocalPlaylist {
        playlist_id: u64,
        track_ids: Vec<u64>,
    },
    DownloadWhisper(WhisperModel),
    DownloadGigaAm,
    DownloadVocalSep,
    UpdateMediaMetadata {
        title: String,
        artist: String,
        playing: bool,
    },
    SetMediaKeysEnabled(bool),
    CheckUpdates,
    DownloadUpdate(UpdateInfo),
    InstallUpdate(PathBuf),
    SaveLyrics {
        track_id: u64,
        artist: String,
        title: String,
        doc: LyricsDoc,
    },
    ClearLyricsCache,
    DeleteLyricsCache {
        track_id: u64,
        artist: String,
        title: String,
    },
    ClearHistory,
    SetFollowing {
        user_id: u64,
        following: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum LyricsStatus {
    Idle,
    Loading,
    Ready(LyricsDoc),
    NotFound,
    Transcribing {
        progress: f32,
        lines: Vec<LyricLine>,
    },
    NoModel,
}

#[derive(Debug)]
pub enum BackendEvent {
    PrefsLoaded {
        dark: bool,
        waveform: WaveformStyle,
        codec: StreamCodec,
        eco: bool,
        eq_preset: EqPreset,
        eq_gains: [f32; 10],
    },
    AuthStatus {
        username: Option<String>,
        error: Option<String>,
    },
    ProfileLoaded(UiProfile),
    WaveLoaded {
        mood: WaveMood,
        tracks: Vec<UiTrack>,
    },
    Status(LiveStatus),
    TrendingLoaded {
        req_id: u64,
        genre: Genre,
        tracks: Vec<UiTrack>,
    },
    SearchResults {
        req_id: u64,
        tracks: Vec<UiTrack>,
        artists: Vec<UiArtist>,
        playlists: Vec<UiPlaylist>,
    },
    TrackDetailsLoaded {
        req_id: u64,
        track_id: u64,
        waveform: Option<Vec<f32>>,
        comments: Vec<UiComment>,
    },
    PlaylistCreated {
        playlist: Option<UiPlaylist>,
        error: Option<String>,
    },
    LocalPlaylistUpdated(UiPlaylist),
    QueueSeedRefreshed {
        seed_track_id: u64,
        tracks: Vec<UiTrack>,
    },
    StorageStatsLoaded(StorageStats),
    PlaylistLoaded(Box<UiMix>),
    ArtistLoaded {
        req_id: u64,
        artist: Box<UiArtist>,
    },
    UrlResolved {
        req_id: u64,
        item: UiResolved,
    },
    ResolveFailed {
        req_id: u64,
        error: String,
    },
    ArtworkLoaded {
        url: String,
        bytes: Vec<u8>,
    },
    ArtworkFailed {
        url: String,
    },
    DislikedLoaded(Vec<u64>),
    OutputDevicesLoaded {
        devices: Vec<String>,
        selected: Option<String>,
    },
    FeedLoaded(Vec<UiTrack>),
    LikesLoaded(Vec<UiTrack>),
    LocalLikesLoaded(Vec<UiTrack>),
    HistoryLoaded(Vec<UiTrack>),
    OfflineListLoaded(Vec<(u64, String, String, u64)>),
    OfflineTracksLoaded(Vec<UiTrack>),
    ResumePositionsLoaded(std::collections::HashMap<u64, f32>),
    PlaylistsLoaded(Vec<UiPlaylist>),
    HomeShelvesLoaded {
        recent: Vec<UiTrack>,
        mixes: Vec<UiMix>,
        related: Vec<UiTrack>,
    },
    OfflineChanged {
        track_id: u64,
        offline: bool,
    },
    LikeFallback {
        track_id: u64,
        liked: bool,
    },
    AudioState {
        track_id: u64,
        playing: bool,
        position_secs: f32,
        duration_secs: f32,
        finished: bool,
    },
    AudioFft(Box<[f32; FFT_BANDS]>),
    LyricsUpdated {
        track_id: u64,
        status: LyricsStatus,
    },
    WhisperStatus {
        installed: bool,
        downloading: bool,
        progress: f32,
        note: Option<String>,
    },
    GigaAmStatus {
        installed: bool,
        downloading: bool,
        progress: f32,
        note: Option<String>,
    },
    VocalSepStatus {
        installed: bool,
        downloading: bool,
        progress: f32,
        note: Option<String>,
    },
    MediaKey(rustcloud_platform::PlatformMediaEvent),
    UpdateAvailable(Option<UpdateInfo>),
    UpdateProgress {
        progress: f32,
        done_path: Option<PathBuf>,
        error: Option<String>,
    },
    LyricsCacheCleared,
    FollowChanged {
        user_id: u64,
        following: bool,
    },
    FollowingsLoaded(Vec<u64>),
    OnboardingState(bool),
    Toast {
        message: String,
        is_error: bool,
    },
    FeedMoreLoaded {
        req_id: u64,
        tracks: Vec<UiTrack>,
    },
    FeedPreviewWaveform {
        track_id: u64,
        bars: Vec<f32>,
    },
    FeedPreviewState {
        track_id: u64,
        playing: bool,
        position_secs: f32,
        duration_secs: f32,
        finished: bool,
    },
    FeedPreviewFft(Box<[f32; FFT_BANDS]>),
    FeedPreviewComments {
        track_id: u64,
        comments: Vec<UiComment>,
    },
    RolesLoaded(std::collections::HashMap<u64, String>),
}

pub struct BackendHandle {
    pub tx: Sender<BackendCmd>,
    pub rx: Receiver<BackendEvent>,
}

pub fn demo_ui_tracks() -> Vec<UiTrack> {
    DEMO_TRACKS
        .iter()
        .map(|t| UiTrack {
            id: t.id.0,
            rank: t.rank.to_owned(),
            title: t.title.to_owned(),
            artist: t.artist.to_owned(),
            artist_id: None,
            genre: t.genre,
            duration_sec: t.duration_sec,
            plays: t.plays.to_owned(),
            likes: t.likes.to_owned(),
            art_hex: t.art_hex,
            liked: t.liked,
            offline: t.offline,
            snipped: false,
            is_hls: false,
            transcoding_url: None,
            transcoding_ext: None,
            artwork_url: None,
            waveform_url: None,
            permalink_url: None,
        })
        .collect()
}

pub fn demo_ui_comments() -> Vec<UiComment> {
    DEMO_COMMENTS
        .iter()
        .map(|c| UiComment {
            timestamp_sec: c.timestamp_sec,
            author: c.author.to_owned(),
            initial: c.initial.to_ascii_uppercase(),
            color_hex: c.color_hex,
            avatar_url: None,
            body: c.body.to_owned(),
        })
        .collect()
}

pub fn demo_ui_artist() -> UiArtist {
    let tracks = demo_ui_tracks();
    let mut popular_tracks = tracks.clone();
    if !popular_tracks.is_empty() {
        popular_tracks.rotate_left(1);
    }
    UiArtist {
        id: 7701,
        username: "kaito.fm".to_owned(),
        city: Some("Токио".to_owned()),
        avatar_url: None,
        banner_url: None,
        followers: 14_200,
        track_count: 38,
        accent_hex: 0xFF5500,
        tracks: tracks.iter().take(4).cloned().collect(),
        popular_tracks: popular_tracks.iter().take(4).cloned().collect(),
        playlists: vec![
            UiPlaylist {
                id: Some(1),
                title: "Night Tapes EP".to_owned(),
                track_count: 4,
                color_hex: 0xFF5500,
                artwork_url: None,
                tracks: tracks.iter().take(4).cloned().collect(),
            },
            UiPlaylist {
                id: Some(2),
                title: "Tokyo Breaks Vol. 2".to_owned(),
                track_count: 9,
                color_hex: 0x2D8A7E,
                artwork_url: None,
                tracks: tracks.iter().take(4).cloned().collect(),
            },
            UiPlaylist {
                id: Some(3),
                title: "Modular Sketches".to_owned(),
                track_count: 6,
                color_hex: 0x7A68C8,
                artwork_url: None,
                tracks: tracks.iter().take(4).cloned().collect(),
            },
            UiPlaylist {
                id: Some(4),
                title: "Live @ Womb".to_owned(),
                track_count: 1,
                color_hex: 0xC78A3E,
                artwork_url: None,
                tracks: tracks.iter().take(1).cloned().collect(),
            },
        ],
        loading: false,
    }
}

pub fn map_api_artist(
    u: &ApiUser,
    tracks: Vec<UiTrack>,
    popular_tracks: Vec<UiTrack>,
    playlists: Vec<UiPlaylist>,
) -> UiArtist {
    let accent_hex = ART_FALLBACK_COLORS[(u.id as usize) % ART_FALLBACK_COLORS.len()];
    UiArtist {
        id: u.id,
        username: if u.username.is_empty() {
            "артист".to_owned()
        } else {
            u.username.clone()
        },
        city: u.city.clone().filter(|c| !c.trim().is_empty()),
        avatar_url: u
            .avatar_url
            .as_deref()
            .map(|url| upgrade_artwork_url(url, "t300x300")),
        banner_url: u.banner_url().map(str::to_owned),
        followers: u.followers_count.unwrap_or(0),
        track_count: u.track_count.unwrap_or(tracks.len() as u64),
        accent_hex,
        tracks,
        popular_tracks,
        playlists,
        loading: false,
    }
}

pub fn map_api_track(idx: usize, t: &ApiTrack, liked: bool) -> UiTrack {
    let genre_str = t.genre.as_deref().unwrap_or("");
    let color = ART_FALLBACK_COLORS[(t.id as usize) % ART_FALLBACK_COLORS.len()];
    // Prefer MP3 progressive, then modern SoundCloud AAC-160k HLS fMP4, skipping abr_sq stubs.
    let tc = t.preferred_transcoding(false);
    let (transcoding_url, transcoding_ext, is_hls) = match tc {
        Some(tc) => {
            let ext = if tc.format.mime_type.contains("mpeg") || tc.preset.contains("mp3") {
                "mp3"
            } else if tc.format.mime_type.contains("mp4") || tc.preset.contains("aac") {
                "mp4"
            } else {
                "ogg"
            };
            (
                Some(tc.url.clone()),
                Some(ext.to_owned()),
                tc.format.protocol == "hls",
            )
        }
        None => (None, None, false),
    };
    UiTrack {
        id: t.id,
        rank: format!("{:02}", idx + 1),
        title: t.title.clone(),
        artist: if t.user.username.is_empty() {
            "неизвестен".to_owned()
        } else {
            t.user.username.clone()
        },
        artist_id: (t.user.id > 0).then_some(t.user.id),
        genre: parse_genre(genre_str),
        duration_sec: (t.duration / 1000) as u32,
        plays: format_compact(t.playback_count.unwrap_or(0)),
        likes: format_compact(t.likes_count.unwrap_or(0)),
        art_hex: color,
        liked,
        offline: false,
        snipped: t.is_snipped(),
        is_hls,
        transcoding_url,
        transcoding_ext,
        artwork_url: t
            .artwork_url
            .as_deref()
            .or(t.user.avatar_url.as_deref())
            .map(|u| upgrade_artwork_url(u, "t300x300")),
        waveform_url: t.waveform_url.clone(),
        permalink_url: t.permalink_url.clone(),
    }
}

pub fn map_api_playlist(p: &ApiPlaylist) -> UiPlaylist {
    let pid = p.id.as_ref().and_then(|v| v.as_u64());
    let color_idx = pid.map(|n| n as usize).unwrap_or(p.title.len());
    let color = ART_FALLBACK_COLORS[color_idx % ART_FALLBACK_COLORS.len()];
    let tracks: Vec<UiTrack> = p
        .tracks
        .iter()
        .filter(|t| t.is_playable())
        .enumerate()
        .map(|(i, t)| map_api_track(i, t, false))
        .collect();
    let artwork_url = p
        .artwork_url
        .as_deref()
        .or_else(|| p.tracks.first().and_then(|t| t.artwork_url.as_deref()))
        .map(|u| upgrade_artwork_url(u, "t300x300"));
    UiPlaylist {
        id: pid,
        title: p.title.clone(),
        track_count: p.track_count,
        color_hex: color,
        artwork_url,
        tracks,
    }
}

pub fn map_api_comment(idx: usize, c: &ApiComment) -> UiComment {
    let author = if c.user.username.is_empty() {
        "слушатель".to_owned()
    } else {
        c.user.username.clone()
    };
    let initial = author
        .chars()
        .next()
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned());
    let avatar_url = c
        .user
        .avatar_url
        .as_deref()
        .map(|u| upgrade_artwork_url(u, "t120x120"));
    UiComment {
        timestamp_sec: (c.timestamp / 1000) as u32,
        author,
        initial,
        color_hex: COMMENT_COLORS[idx % COMMENT_COLORS.len()],
        avatar_url,
        body: c.body.clone(),
    }
}

/// Downsamples raw SoundCloud waveform samples into `target` normalized bars in `0.14..=0.96`.
/// Uses a robust floor (5th percentile) and contrast curve so loud tracks keep dynamic shape.
pub fn normalize_waveform(samples: &[u32], target: usize) -> Vec<f32> {
    if samples.is_empty() || target == 0 {
        return Vec::new();
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let floor = sorted[sorted.len() / 20] as f32;
    let max_val = (*sorted.last().unwrap_or(&1)).max(1) as f32;
    let span = (max_val - floor).max(max_val * 0.25).max(1.0);
    (0..target)
        .map(|i| {
            let start = i * samples.len() / target;
            let end = ((i + 1) * samples.len() / target)
                .max(start + 1)
                .min(samples.len());
            let avg: f32 =
                samples[start..end].iter().map(|&v| v as f32).sum::<f32>() / (end - start) as f32;
            let norm = ((avg - floor) / span).clamp(0.0, 1.0).powf(1.35);
            (0.14 + norm * 0.82).clamp(0.14, 0.96)
        })
        .collect()
}

pub fn format_compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn map_api_profile(u: &rustcloud_api::ApiUser) -> UiProfile {
    UiProfile {
        id: u.id,
        username: u.username.clone(),
        avatar_url: u
            .avatar_url
            .as_deref()
            .map(|url| upgrade_artwork_url(url, "t300x300")),
        banner_url: u.banner_url().map(str::to_owned),
        followers: u.followers_count.unwrap_or(0),
        tracks_count: u.track_count.unwrap_or(0),
    }
}

/// Maps verbose English SoundCloud shelf titles to crisp short Russian badges (never mid-word cut).
pub fn translate_shelf_tag(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("more of what you") || lower.contains("like") {
        "Для вас".to_owned()
    } else if lower.contains("discover") || lower.contains("made for") {
        "Открытия".to_owned()
    } else if lower.contains("recent") || lower.contains("history") {
        "Недавнее".to_owned()
    } else if lower.contains("buzzing") || lower.contains("watch") {
        "Новые имена".to_owned()
    } else if lower.contains("curated") {
        "Редакция".to_owned()
    } else if lower.contains("trending") || lower.contains("chart") {
        "Чарт".to_owned()
    } else if lower.contains("essential") || lower.contains("winter") || lower.contains("summer") {
        "Сезон".to_owned()
    } else {
        "Подборка".to_owned()
    }
}

fn parse_genre(raw: &str) -> Genre {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("ambient") || lower.contains("chill") {
        Genre::Ambient
    } else if lower.contains("break") || lower.contains("garage") || lower.contains("drum") {
        Genre::Breakbeat
    } else if lower.contains("lo-fi") || lower.contains("lofi") || lower.contains("hip") {
        Genre::LoFi
    } else if lower.contains("electr")
        || lower.contains("house")
        || lower.contains("techno")
        || lower.contains("dub")
    {
        Genre::Electronic
    } else {
        Genre::All
    }
}

fn genre_slug(genre: Genre) -> Option<&'static str> {
    match genre {
        Genre::All => None,
        Genre::Electronic => Some("electronic"),
        Genre::Ambient => Some("ambient"),
        Genre::Breakbeat => Some("house"),
        Genre::LoFi => Some("hiphoprap"),
    }
}

fn data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.is_empty()
    {
        return PathBuf::from(local).join("RustCloud");
    }
    std::env::temp_dir().join("rustcloud-data")
}

/// Spawns the background worker thread hosting SQLite WAL, DiskCache, Keyring, and Tokio HTTP.
pub fn spawn_backend(wake: Waker) -> BackendHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<BackendCmd>();
    let (evt_tx, evt_rx) = mpsc::channel::<BackendEvent>();
    let cmd_tx_self = cmd_tx.clone();

    let emit = move |ev: BackendEvent| {
        let _ = evt_tx.send(ev);
        wake();
    };

    thread::Builder::new()
        .name("rustcloud-backend".to_owned())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                emit(BackendEvent::Status(LiveStatus::Error(
                    "runtime init failed".to_owned(),
                )));
                return;
            };

            let dir = data_dir();
            let db = Database::open(dir.join("rustcloud.sqlite"))
                .or_else(|_| Database::open_in_memory())
                .ok();
            // Keep cover disk cache compact (64 MB ≈ 3000 thumbnails) to save SSD space & wear.
            const COVER_CACHE_LIMIT_BYTES: u64 = 64 * 1024 * 1024;
            let disk_cache = DiskCache::new(&dir, COVER_CACHE_LIMIT_BYTES.min(DEFAULT_CACHE_LIMIT_BYTES))
                .ok()
                .map(std::sync::Arc::new);
            let artwork_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(10));
            let keyring = KeyringStore::new();
            let Ok(api) = SoundCloudClient::new(DEFAULT_BASE_URL) else {
                emit(BackendEvent::Status(LiveStatus::Error(
                    "http init failed".to_owned(),
                )));
                return;
            };

            let mut audio = AudioEngine::new();
            let emit_media = emit.clone();
            let media_bridge = rustcloud_platform::MediaBridge::start(move |ev| {
                emit_media(BackendEvent::MediaKey(ev));
            });
            let mut active_audio_id: u64 = 0;
            let mut eco_enabled = false;
            let mut desired_playing = true;
            let play_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let mut active_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>> = None;
            let (ready_tx, ready_rx) =
                mpsc::channel::<(u64, u64, String, Vec<u8>, u32, bool)>();
            let (hls_ready_tx, hls_ready_rx) =
                mpsc::channel::<(u64, u64, String, HlsSegmentStream)>();
            let (head_tx, head_rx) = mpsc::channel::<(u64, String, Vec<u8>)>();
            let (lyrics_save_tx, lyrics_save_rx) = mpsc::channel::<(u64, LyricsDoc)>();
            let (roles_save_tx, roles_save_rx) = mpsc::channel::<String>();
            let (like_fallback_tx, like_fallback_rx) = mpsc::channel::<(u64, bool)>();
            let (offline_done_tx, offline_done_rx) =
                mpsc::channel::<(Box<UiTrack>, Option<Vec<u8>>)>();
            let (hydrate_tx, hydrate_rx) =
                mpsc::channel::<(u64, Vec<rustcloud_api::ApiTrack>)>();
            let mut transcribe_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>> = None;
            let mut active_duration_ms: u32 = 0;

            // Dedicated lazy AudioEngine for isolated Feed 25s previews (never touches main track/dock/history).
            let mut feed_audio: Option<AudioEngine> = None;
            let mut feed_audio_id: u64 = 0;
            let mut feed_duration_ms: u32 = 0;
            let mut feed_start_ratio: f32 = 0.45;
            let feed_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let mut feed_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>> = None;
            let (feed_ready_tx, feed_ready_rx) =
                mpsc::channel::<(u64, u64, String, Vec<u8>, u32, f32)>();
            let (feed_hls_tx, feed_hls_rx) =
                mpsc::channel::<(u64, u64, String, HlsSegmentStream, f32)>();

            // Small RAM-only hot cache (<= 64 MB, max 4 tracks) so streaming never wears out the user's SSD.
            const RAM_AUDIO_CAP_BYTES: usize = 64 * 1024 * 1024;
            let mut ram_audio: std::collections::VecDeque<(u64, String, Vec<u8>)> =
                std::collections::VecDeque::new();
            // Tiny RAM prefetch cache of track beginnings ONLY (init + first 2 HLS segments, <= 4 MB total).
            const PREFETCH_HEAD_CAP_BYTES: usize = 4 * 1024 * 1024;
            let mut prefetch_heads: std::collections::VecDeque<(u64, String, Vec<u8>)> =
                std::collections::VecDeque::new();
            let mut preview_audio_id: u64 = 0;

            loop {
                // Persist newly fetched/transcribed lyrics in SQLite without blocking async workers.
                while let Ok((tid, doc)) = lyrics_save_rx.try_recv() {
                    persist_lyrics_doc(db.as_ref(), &dir, tid, &doc, None);
                }
                while let Ok(raw_roles) = roles_save_rx.try_recv() {
                    if let Some(ref d) = db {
                        let now_ts = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|v| v.as_secs() as i64)
                            .unwrap_or(0);
                        let _ = d.set_setting_raw(SETTING_ROLES_JSON, &raw_roles);
                        let _ = d.set_setting_raw(SETTING_ROLES_FETCHED_AT, &now_ts.to_string());
                    }
                }
                while let Ok((tid, liked)) = like_fallback_rx.try_recv() {
                    if let Some(ref d) = db {
                        save_local_like_id(d, tid, liked);
                        emit(BackendEvent::LocalLikesLoaded(load_local_likes(Some(d))));
                    }
                    emit(BackendEvent::LikeFallback {
                        track_id: tid,
                        liked,
                    });
                }
                while let Ok((track, bytes_opt)) = offline_done_rx.try_recv() {
                    let Some(ref cache) = disk_cache else {
                        continue;
                    };
                    let off_key = format!("offline:{}", track.id);
                    if let Some(bytes) = bytes_opt
                        && cache.put_offline(&off_key, &bytes).is_ok()
                    {
                        let byte_len = bytes.len() as u64;
                        if let Some(ref d) = db {
                            let mut rec =
                                TrackRecord::new(TrackId(track.id), &track.title, &track.artist);
                            rec.artist_id = track.artist_id;
                            rec.duration_sec = track.duration_sec;
                            rec.artwork_url = track.artwork_url.clone();
                            rec.stream_url = track.transcoding_url.clone();
                            rec.waveform_url = track.waveform_url.clone();
                            rec.permalink_url = track.permalink_url.clone();
                            let _ = d.upsert_track(&rec);
                            let now_ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|v| v.as_secs() as i64)
                                .unwrap_or(0);
                            let _ = d.upsert_offline_download(&OfflineDownload {
                                track_id: TrackId(track.id),
                                playlist_id: None,
                                status: OfflineStatus::Completed,
                                bytes_done: byte_len,
                                bytes_total: byte_len,
                                file_path: None,
                                error: None,
                                created_at: now_ts,
                                updated_at: now_ts,
                            });
                            emit(BackendEvent::OfflineListLoaded(load_offline_list(Some(d))));
                            emit(BackendEvent::OfflineTracksLoaded(load_offline_tracks(
                                Some(d),
                            )));
                        }
                        emit(BackendEvent::OfflineChanged {
                            track_id: track.id,
                            offline: true,
                        });
                        emit(BackendEvent::Toast {
                            message: "Трек скачан в офлайн".to_owned(),
                            is_error: false,
                        });
                    } else {
                        emit(BackendEvent::Toast {
                            message: "Не удалось сохранить трек офлайн".to_owned(),
                            is_error: true,
                        });
                        emit(BackendEvent::Status(LiveStatus::Error(
                            "не удалось сохранить офлайн".to_owned(),
                        )));
                    }
                }

                // Persist hydrated local playlist tracks back into SQLite (covers, stream URLs, counts).
                while let Ok((pid, fetched)) = hydrate_rx.try_recv() {
                    if let Some(ref d) = db {
                        for t in fetched {
                            let mapped = map_api_track(0, &t, false);
                            let mut rec =
                                TrackRecord::new(TrackId(t.id), &mapped.title, &mapped.artist);
                            rec.artist_id = mapped.artist_id;
                            rec.duration_sec = mapped.duration_sec;
                            rec.artwork_url = mapped.artwork_url;
                            rec.stream_url = mapped.transcoding_url;
                            rec.waveform_url = mapped.waveform_url;
                            rec.permalink_url = mapped.permalink_url;
                            rec.play_count = t.playback_count.unwrap_or(0);
                            rec.like_count = t.likes_count.unwrap_or(0);
                            if let Err(err) = d.upsert_track(&rec) {
                                logger::log_error(
                                    "playlist",
                                    &format!("hydrate upsert_track failed for {}: {err}", t.id),
                                );
                            }
                        }
                        if let Some(updated) = load_local_playlists(Some(d))
                            .into_iter()
                            .find(|p| p.id == Some(pid))
                        {
                            emit(BackendEvent::LocalPlaylistUpdated(updated));
                        }
                        emit(BackendEvent::LocalLikesLoaded(load_local_likes(Some(d))));
                    }
                }

                // Drain completed low-RAM head prefetches for upcoming queued tracks.
                while let Ok((tid, ext, bytes)) = head_rx.try_recv() {
                    if bytes.len() <= PREFETCH_HEAD_CAP_BYTES {
                        prefetch_heads.retain(|(id, _, _)| *id != tid);
                        let mut total: usize =
                            prefetch_heads.iter().map(|(_, _, b)| b.len()).sum();
                        while total + bytes.len() > PREFETCH_HEAD_CAP_BYTES
                            || prefetch_heads.len() >= 3
                        {
                            if let Some((_, _, old)) = prefetch_heads.pop_front() {
                                total = total.saturating_sub(old.len());
                            } else {
                                break;
                            }
                        }
                        prefetch_heads.push_back((tid, ext, bytes));
                    }
                }

                // Drain resolved ring-buffer HLS streams (constant O(1) RAM, zero SSD writes).
                while let Ok((gen_id, tid, ext, hls_stream)) = hls_ready_rx.try_recv() {
                    if gen_id != play_gen.load(std::sync::atomic::Ordering::Acquire) {
                        continue;
                    }
                    let dur_ms = hls_stream.duration_ms;
                    active_audio_id = tid;
                    active_duration_ms = dur_ms;
                    preview_audio_id = 0;
                    match audio.play_segmented_hls(hls_stream, Some(&ext)) {
                        Ok(()) => {
                            if !desired_playing {
                                audio.pause();
                            }
                            emit(BackendEvent::AudioState {
                                track_id: tid,
                                playing: desired_playing,
                                position_secs: 0.0,
                                duration_secs: dur_ms as f32 / 1000.0,
                                finished: false,
                            });
                        }
                        Err(err) => {
                            logger::log_error("audio", &format!("hls stream failed for {tid}: {err}"));
                            emit(BackendEvent::Status(LiveStatus::Error(
                                "ошибка потока".to_owned(),
                            )));
                        }
                    }
                }

                // Drain completed async track downloads before handling next command.
                while let Ok((gen_id, tid, ext, bytes, dur_ms, from_network)) = ready_rx.try_recv() {
                    if gen_id != play_gen.load(std::sync::atomic::Ordering::Acquire) {
                        continue;
                    }
                    if from_network && bytes.len() <= RAM_AUDIO_CAP_BYTES {
                        ram_audio.retain(|(id, _, _)| *id != tid);
                        let mut total_bytes: usize =
                            ram_audio.iter().map(|(_, _, b)| b.len()).sum();
                        while total_bytes + bytes.len() > RAM_AUDIO_CAP_BYTES
                            || ram_audio.len() >= 4
                        {
                            if let Some((_, _, old)) = ram_audio.pop_front() {
                                total_bytes = total_bytes.saturating_sub(old.len());
                            } else {
                                break;
                            }
                        }
                        ram_audio.push_back((tid, ext.clone(), bytes.clone()));
                    }
                    // If this track already started playing from its head preview, swap seamlessly!
                    if preview_audio_id == tid && audio.is_preview() {
                        if from_network {
                            preview_audio_id = 0;
                            audio.swap_source(bytes, Some(&ext));
                        }
                        continue;
                    }
                    // Initial head preview sent for a non-prefetched track: start playback NOW!
                    if !from_network && preview_audio_id == 0 && active_cancel.is_some() {
                        preview_audio_id = tid;
                        active_audio_id = tid;
                        active_duration_ms = dur_ms;
                        if audio
                            .play_preview_bytes_with_duration(bytes, Some(&ext), dur_ms)
                            .is_ok()
                        {
                            if !desired_playing {
                                audio.pause();
                            }
                            emit(BackendEvent::AudioState {
                                track_id: tid,
                                playing: desired_playing,
                                position_secs: 0.0,
                                duration_secs: dur_ms as f32 / 1000.0,
                                finished: false,
                            });
                        }
                        continue;
                    }
                    preview_audio_id = 0;
                    active_audio_id = tid;
                    active_duration_ms = dur_ms;
                    match audio.play_bytes_with_duration(bytes, Some(&ext), dur_ms) {
                        Ok(()) => {
                            if !desired_playing {
                                audio.pause();
                            }
                            emit(BackendEvent::AudioState {
                                track_id: tid,
                                playing: desired_playing,
                                position_secs: 0.0,
                                duration_secs: dur_ms as f32 / 1000.0,
                                finished: false,
                            });
                        }
                        Err(err) => {
                            logger::log_error("audio", &format!("play_bytes failed for {tid}: {err}"));
                            emit(BackendEvent::Status(LiveStatus::Error(
                                "ошибка декодирования".to_owned(),
                            )));
                        }
                    }
                }

                // Drain isolated Feed preview streams (HLS or progressive bytes) — never touches main player.
                while let Ok((gen_id, tid, ext, hls_stream, start_r)) = feed_hls_rx.try_recv() {
                    if gen_id != feed_gen.load(std::sync::atomic::Ordering::Acquire) {
                        continue;
                    }
                    let dur_ms = hls_stream.duration_ms;
                    feed_audio_id = tid;
                    feed_duration_ms = dur_ms;
                    feed_start_ratio = start_r;
                    let fa = feed_audio.get_or_insert_with(AudioEngine::new);
                    if let Ok(()) = fa.play_segmented_hls(hls_stream, Some(&ext)) {
                        if start_r > 0.01 {
                            fa.seek(start_r.clamp(0.0, 0.96));
                        }
                        let dur_s = dur_ms as f32 / 1000.0;
                        emit(BackendEvent::FeedPreviewState {
                            track_id: tid,
                            playing: true,
                            position_secs: start_r * dur_s,
                            duration_secs: dur_s,
                            finished: false,
                        });
                    }
                }
                while let Ok((gen_id, tid, ext, bytes, dur_ms, start_r)) = feed_ready_rx.try_recv() {
                    if gen_id != feed_gen.load(std::sync::atomic::Ordering::Acquire) {
                        continue;
                    }
                    feed_audio_id = tid;
                    feed_duration_ms = dur_ms;
                    feed_start_ratio = start_r;
                    let fa = feed_audio.get_or_insert_with(AudioEngine::new);
                    if let Ok(()) = fa.play_bytes_with_duration(bytes, Some(&ext), dur_ms) {
                        if start_r > 0.01 {
                            fa.seek(start_r.clamp(0.0, 0.96));
                        }
                        let dur_s = dur_ms as f32 / 1000.0;
                        emit(BackendEvent::FeedPreviewState {
                            track_id: tid,
                            playing: true,
                            position_secs: start_r * dur_s,
                            duration_secs: dur_s,
                            finished: false,
                        });
                    }
                }

                let snap = audio.snapshot();
                let feed_snap = feed_audio.as_ref().map(|fa| fa.snapshot());
                let feed_active = feed_audio_id != 0
                    && feed_snap
                        .as_ref()
                        .is_some_and(|s| s.playing || s.finished);
                let cmd = if (snap.playing || snap.finished) && active_audio_id != 0
                    || active_cancel.is_some()
                    || feed_active
                    || feed_cancel.is_some()
                {
                    match cmd_rx.recv_timeout(FFT_POLL_INTERVAL) {
                        Ok(cmd) => cmd,
                        Err(RecvTimeoutError::Timeout) => {
                            if let Some(err) = audio.take_error() {
                                logger::log_error("audio", &err);
                                emit(BackendEvent::Status(LiveStatus::Error(err)));
                            }
                            if active_audio_id != 0 && (snap.playing || snap.finished) {
                                let next = audio.snapshot();
                                let finished = audio.take_finished();
                                emit(BackendEvent::AudioState {
                                    track_id: active_audio_id,
                                    playing: next.playing,
                                    position_secs: next.position_secs,
                                    duration_secs: next
                                        .duration_secs
                                        .max(active_duration_ms as f32 / 1000.0),
                                    finished,
                                });
                                if next.playing && !eco_enabled {
                                    emit(BackendEvent::AudioFft(Box::new(next.fft_bands)));
                                }
                            }
                            if feed_active
                                && let Some(ref mut fa) = feed_audio
                            {
                                let fnext = fa.snapshot();
                                let mut fdone = fa.take_finished();
                                let fdur = fnext
                                    .duration_secs
                                    .max(feed_duration_ms as f32 / 1000.0);
                                let end_sec = if fdur >= 35.0 {
                                    (feed_start_ratio * fdur + 25.0).min(fdur)
                                } else {
                                    fdur
                                };
                                if fdur > 1.0 && fnext.position_secs >= end_sec {
                                    fa.stop();
                                    fdone = true;
                                }
                                emit(BackendEvent::FeedPreviewState {
                                    track_id: feed_audio_id,
                                    playing: fnext.playing && !fdone,
                                    position_secs: fnext.position_secs,
                                    duration_secs: fdur,
                                    finished: fdone,
                                });
                                if fnext.playing && !fdone && !eco_enabled {
                                    emit(BackendEvent::FeedPreviewFft(Box::new(fnext.fft_bands)));
                                }
                                if fdone {
                                    feed_audio_id = 0;
                                }
                            }
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match cmd_rx.recv() {
                        Ok(cmd) => cmd,
                        Err(_) => break,
                    }
                };
                match cmd {
                    BackendCmd::Bootstrap => {
                        if let Some(ref db) = db {
                            let explicit_onb =
                                db.get_setting::<bool>(SETTING_ONBOARDING_DONE).ok().flatten();
                            let onboarding_done = if let Some(done) = explicit_onb {
                                done
                            } else {
                                // Existing users upgrading from <= v0.1.5 already have prefs,
                                // history, likes, or a stored keyring token — never re-show onboarding.
                                let has_prior_prefs = db
                                    .get_setting::<bool>(SETTING_DARK)
                                    .ok()
                                    .flatten()
                                    .is_some()
                                    || db
                                        .get_setting::<String>(SETTING_WAVEFORM)
                                        .ok()
                                        .flatten()
                                        .is_some()
                                    || db
                                        .get_setting::<String>(SETTING_CODEC)
                                        .ok()
                                        .flatten()
                                        .is_some()
                                    || !db.history(1).unwrap_or_default().is_empty()
                                    || !load_local_likes(Some(db)).is_empty()
                                    || keyring
                                        .get_oauth_token()
                                        .ok()
                                        .flatten()
                                        .is_some_and(|t| !t.trim().is_empty());
                                if has_prior_prefs {
                                    let _ = db.set_setting(SETTING_ONBOARDING_DONE, &true);
                                    true
                                } else {
                                    false
                                }
                            };
                            emit(BackendEvent::OnboardingState(onboarding_done));
                            let dark = db
                                .get_setting::<bool>(SETTING_DARK)
                                .ok()
                                .flatten()
                                .unwrap_or(true);
                            let waveform = db
                                .get_setting::<String>(SETTING_WAVEFORM)
                                .ok()
                                .flatten()
                                .map(|s| decode_waveform(&s))
                                .unwrap_or(WaveformStyle::Pulse);
                            let codec = db
                                .get_setting::<String>(SETTING_CODEC)
                                .ok()
                                .flatten()
                                .map(|s| decode_codec(&s))
                                .unwrap_or(StreamCodec::Opus);
                            let eco = db
                                .get_setting::<bool>(SETTING_ECO)
                                .ok()
                                .flatten()
                                .unwrap_or(false);
                            let eq_preset = db
                                .get_setting::<String>(SETTING_EQ)
                                .ok()
                                .flatten()
                                .map(|s| decode_eq(&s))
                                .unwrap_or(EqPreset::Flat);
                            let eq_gains = db
                                .get_setting::<[f32; 10]>(SETTING_EQ_GAINS)
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| eq_preset.gains_db());
                            eco_enabled = eco;
                            audio.set_eco(eco);
                            if eq_preset == EqPreset::Custom {
                                audio.set_eq_gains(eq_gains);
                            } else {
                                audio.set_eq_preset(eq_preset);
                            }
                            emit(BackendEvent::PrefsLoaded {
                                dark,
                                waveform,
                                codec,
                                eco,
                                eq_preset,
                                eq_gains,
                            });

                            if let Ok(Some(cached_cid)) = db.get_setting_raw(SETTING_CLIENT_ID)
                                && !cached_cid.is_empty()
                            {
                                api.set_client_id(cached_cid);
                            }
                            if let Ok(Some(disliked)) =
                                db.get_setting::<Vec<u64>>(SETTING_DISLIKED)
                                && !disliked.is_empty()
                            {
                                emit(BackendEvent::DislikedLoaded(disliked));
                            }
                            let selected_dev = db
                                .get_setting_raw(SETTING_AUDIO_DEVICE)
                                .ok()
                                .flatten()
                                .filter(|s| !s.is_empty());
                            audio.set_output_device(selected_dev.clone());
                            emit(BackendEvent::OutputDevicesLoaded {
                                devices: AudioEngine::list_output_devices(),
                                selected: selected_dev,
                            });
                            let local_pls = load_local_playlists(Some(db));
                            let hydrate_jobs: Vec<(u64, Vec<u64>)> = local_pls
                                .iter()
                                .filter_map(|pl| {
                                    let pid = pl.id?;
                                    let missing: Vec<u64> = pl
                                        .tracks
                                        .iter()
                                        .filter(|t| {
                                            t.artwork_url.is_none()
                                                || t.transcoding_url.is_none()
                                                || t.plays.is_empty()
                                        })
                                        .map(|t| t.id)
                                        .take(40)
                                        .collect();
                                    (!missing.is_empty()).then_some((pid, missing))
                                })
                                .collect();
                            if !local_pls.is_empty() {
                                emit(BackendEvent::PlaylistsLoaded(local_pls));
                            }
                            for (pid, missing) in hydrate_jobs {
                                let api_h = api.clone();
                                let htx = hydrate_tx.clone();
                                rt.spawn(async move {
                                    if let Ok(full) = api_h.tracks_by_ids(&missing).await
                                        && !full.is_empty()
                                    {
                                        let _ = htx.send((pid, full));
                                    }
                                });
                            }
                            let local_likes = load_local_likes(Some(db));
                            emit(BackendEvent::LocalLikesLoaded(local_likes));
                            emit(BackendEvent::HistoryLoaded(load_history(Some(db))));
                            let local_follows: Vec<u64> = db
                                .get_setting::<Vec<u64>>(SETTING_LOCAL_FOLLOWED_IDS)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            for uid in local_follows {
                                emit(BackendEvent::FollowChanged {
                                    user_id: uid,
                                    following: true,
                                });
                            }
                            emit(BackendEvent::OfflineListLoaded(load_offline_list(Some(db))));
                            emit(BackendEvent::OfflineTracksLoaded(load_offline_tracks(
                                Some(db),
                            )));
                            let resumes: std::collections::HashMap<u64, f32> = db
                                .get_setting(SETTING_RESUME_POSITIONS)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            if !resumes.is_empty() {
                                emit(BackendEvent::ResumePositionsLoaded(resumes));
                            }
                            let models_dir = dir.join("models");
                            emit(BackendEvent::WhisperStatus {
                                installed: find_whisper_cli(&models_dir).is_some(),
                                downloading: false,
                                progress: 0.0,
                                note: find_whisper_cli(&models_dir).and_then(|(_, m)| {
                                    m.file_name()
                                        .map(|n| format!("Модель: {}", n.to_string_lossy()))
                                }),
                            });
                            emit(BackendEvent::GigaAmStatus {
                                installed: find_gigaam_cli(&models_dir).is_some(),
                                downloading: false,
                                progress: 0.0,
                                note: None,
                            });
                            emit(BackendEvent::VocalSepStatus {
                                installed: find_vocal_sep_cli(&models_dir).is_some(),
                                downloading: false,
                                progress: 0.0,
                                note: None,
                            });
                            let api_upd = api.clone();
                            let emit_upd = emit.clone();
                            rt.spawn(async move {
                                if let Some(info) = check_github_update(&api_upd).await {
                                    emit_upd(BackendEvent::UpdateAvailable(Some(info)));
                                }
                            });
                            let now_ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|v| v.as_secs() as i64)
                                .unwrap_or(0);
                            let cached_roles = db
                                .get_setting_raw(SETTING_ROLES_JSON)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            if !cached_roles.is_empty() {
                                let map = parse_roles_json(&cached_roles);
                                if !map.is_empty() {
                                    emit(BackendEvent::RolesLoaded(map));
                                }
                            }
                            let fetched_at = db
                                .get_setting_raw(SETTING_ROLES_FETCHED_AT)
                                .ok()
                                .flatten()
                                .and_then(|s| s.trim().parse::<i64>().ok())
                                .unwrap_or(0);
                            if cached_roles.is_empty() || now_ts.saturating_sub(fetched_at) >= ROLES_TTL_SECS {
                                let api_roles = api.clone();
                                let emit_roles = emit.clone();
                                let save_roles = roles_save_tx.clone();
                                rt.spawn(async move {
                                    if let Ok(bytes) = api_roles.fetch_bytes(ROLES_URL).await
                                        && let Ok(raw) = String::from_utf8(bytes)
                                    {
                                        let map = parse_roles_json(&raw);
                                        if !map.is_empty() {
                                            let _ = save_roles.send(raw);
                                            emit_roles(BackendEvent::RolesLoaded(map));
                                        }
                                    }
                                });
                            }
                        } else {
                            emit(BackendEvent::OutputDevicesLoaded {
                                devices: AudioEngine::list_output_devices(),
                                selected: None,
                            });
                        }

                        if let Ok(Some(tok)) = keyring.get_oauth_token() {
                            api.set_oauth_token(tok);
                            match rt.block_on(api.me()) {
                                Ok(me) => {
                                    let profile = map_api_profile(&me);
                                    emit(BackendEvent::AuthStatus {
                                        username: Some(me.username),
                                        error: None,
                                    });
                                    emit(BackendEvent::ProfileLoaded(profile));
                                    if let Ok(fids) = rt.block_on(api.my_followings_ids(200)) {
                                        emit(BackendEvent::FollowingsLoaded(fids));
                                    }
                                    load_user_library(&rt, &api, db.as_ref(), &emit);
                                    load_home_shelves(
                                        &rt,
                                        &api,
                                        db.as_ref(),
                                        disk_cache.as_deref(),
                                        &emit,
                                    );
                                }
                                Err(_) => {
                                    api.clear_oauth_token();
                                    emit(BackendEvent::AuthStatus {
                                        username: None,
                                        error: Some("Сохранённый токен истёк".to_owned()),
                                    });
                                }
                            }
                        }

                        emit(BackendEvent::Status(LiveStatus::Connecting));
                        let bootstrapped = rt.block_on(api.bootstrap_guest_client_id());
                        if let Ok(ref cid) = bootstrapped
                            && let Some(ref db) = db
                        {
                            let _ = db.set_setting_raw(SETTING_CLIENT_ID, cid);
                        }

                        match rt.block_on(api.trending_tracks(None, 24)) {
                            Ok(page) => {
                                let tracks = map_and_cache_tracks(
                                    db.as_ref(),
                                    disk_cache.as_deref(),
                                    &page.collection,
                                );
                                logger::log_info(
                                    "bootstrap",
                                    &format!("loaded {} playable trending tracks", tracks.len()),
                                );
                                emit(BackendEvent::Status(LiveStatus::Live));
                                emit(BackendEvent::TrendingLoaded {
                                    req_id: 0,
                                    genre: Genre::All,
                                    tracks,
                                });
                            }
                            Err(err) => {
                                logger::log_error("trending", &err.to_string());
                                emit(BackendEvent::Status(LiveStatus::OfflineDemo));
                            }
                        }
                        load_home_shelves(&rt, &api, db.as_ref(), disk_cache.as_deref(), &emit);
                    }
                    BackendCmd::LoadTrending { req_id, genre } => {
                        match rt.block_on(api.trending_tracks(genre_slug(genre), 20)) {
                            Ok(page) => {
                                let tracks = map_and_cache_tracks(
                                    db.as_ref(),
                                    disk_cache.as_deref(),
                                    &page.collection,
                                );
                                emit(BackendEvent::Status(LiveStatus::Live));
                                emit(BackendEvent::TrendingLoaded {
                                    req_id,
                                    genre,
                                    tracks,
                                });
                            }
                            Err(err) => {
                                if matches!(err, rustcloud_api::ApiError::Unauthorized)
                                    && let Ok(cid) = rt.block_on(api.bootstrap_guest_client_id())
                                    && let Some(ref db) = db
                                {
                                    let _ = db.set_setting_raw(SETTING_CLIENT_ID, &cid);
                                }
                                emit(BackendEvent::Status(LiveStatus::Error(
                                    "тренды недоступны".to_owned(),
                                )));
                            }
                        }
                    }
                    BackendCmd::Search { req_id, query } => {
                        let trimmed = query.trim().to_owned();
                        if trimmed.is_empty() {
                            emit(BackendEvent::SearchResults {
                                req_id,
                                tracks: Vec::new(),
                                artists: Vec::new(),
                                playlists: Vec::new(),
                            });
                            continue;
                        }
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        rt.spawn(async move {
                            let (tr_res, u_res, pl_res) = tokio::join!(
                                api_clone.search_tracks(&trimmed, 3),
                                api_clone.search_users(&trimmed, 3),
                                api_clone.search_playlists(&trimmed, 3),
                            );
                            let tracks = tr_res
                                .map(|p| {
                                    p.collection
                                        .iter()
                                        .filter(|t| t.is_playable())
                                        .take(3)
                                        .enumerate()
                                        .map(|(i, t)| map_api_track(i, t, false))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            let artists = u_res
                                .map(|p| {
                                    p.collection
                                        .iter()
                                        .take(3)
                                        .map(|u| {
                                            map_api_artist(u, Vec::new(), Vec::new(), Vec::new())
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            let playlists = pl_res
                                .map(|p| {
                                    p.collection
                                        .iter()
                                        .take(3)
                                        .map(map_api_playlist)
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            emit_clone(BackendEvent::SearchResults {
                                req_id,
                                tracks,
                                artists,
                                playlists,
                            });
                        });
                    }
                    BackendCmd::LoadTrackDetails {
                        req_id,
                        track_id,
                        waveform_url,
                    } => {
                        let waveform = waveform_url.and_then(|url| {
                            rt.block_on(api.fetch_waveform(&url))
                                .ok()
                                .map(|wf| normalize_waveform(&wf.samples, 168))
                                .filter(|bars| !bars.is_empty())
                        });
                        let comments = rt
                            .block_on(api.track_comments(track_id, 20))
                            .map(|page| {
                                page.collection
                                    .iter()
                                    .enumerate()
                                    .map(|(i, c)| map_api_comment(i, c))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        emit(BackendEvent::TrackDetailsLoaded {
                            req_id,
                            track_id,
                            waveform,
                            comments,
                        });
                    }
                    BackendCmd::LoadFeedMore {
                        req_id,
                        seed_track_id,
                    } => {
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        rt.spawn(async move {
                            let tracks = match api_clone.related_tracks(seed_track_id, 20).await {
                                Ok(raw) => raw
                                    .iter()
                                    .filter(|t| t.is_playable() && t.id != seed_track_id)
                                    .enumerate()
                                    .map(|(i, t)| map_api_track(i, t, false))
                                    .collect(),
                                Err(_) => Vec::new(),
                            };
                            emit_clone(BackendEvent::FeedMoreLoaded { req_id, tracks });
                        });
                    }
                    BackendCmd::PlayFeedPreview {
                        track_id,
                        transcoding_url,
                        ext,
                        is_hls,
                        duration_sec,
                        start_ratio,
                        waveform_url,
                    } => {
                        if let Some(prev) = feed_cancel.take() {
                            prev.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        let my_gen =
                            feed_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                        let dur_ms = duration_sec.saturating_mul(1000);
                        feed_audio_id = track_id;
                        feed_duration_ms = dur_ms;
                        feed_start_ratio = start_ratio;
                        if let Some(ref mut fa) = feed_audio {
                            fa.stop();
                        }
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        feed_cancel = Some(std::sync::Arc::clone(&cancel));
                        let api_wf = api.clone();
                        let emit_wf = emit.clone();
                        let cancel_wf = std::sync::Arc::clone(&cancel);
                        let gen_wf = std::sync::Arc::clone(&feed_gen);
                        if let Some(wurl) = waveform_url {
                            rt.spawn(async move {
                                tokio::time::sleep(Duration::from_millis(120)).await;
                                if cancel_wf.load(std::sync::atomic::Ordering::Relaxed)
                                    || my_gen != gen_wf.load(std::sync::atomic::Ordering::Acquire)
                                {
                                    return;
                                }
                                if let Ok(wf) = api_wf.fetch_waveform(&wurl).await
                                    && my_gen == gen_wf.load(std::sync::atomic::Ordering::Acquire)
                                {
                                    let bars = normalize_waveform(&wf.samples, 120);
                                    if !bars.is_empty() {
                                        emit_wf(BackendEvent::FeedPreviewWaveform {
                                            track_id,
                                            bars,
                                        });
                                    }
                                }
                            });
                        }
                        let api_cm = api.clone();
                        let emit_cm = emit.clone();
                        let cancel_cm = std::sync::Arc::clone(&cancel);
                        let gen_cm = std::sync::Arc::clone(&feed_gen);
                        rt.spawn(async move {
                            tokio::time::sleep(Duration::from_millis(180)).await;
                            if cancel_cm.load(std::sync::atomic::Ordering::Relaxed)
                                || my_gen != gen_cm.load(std::sync::atomic::Ordering::Acquire)
                            {
                                return;
                            }
                            if let Ok(page) = api_cm.track_comments(track_id, 25).await
                                && my_gen == gen_cm.load(std::sync::atomic::Ordering::Acquire)
                            {
                                let comments: Vec<UiComment> = page
                                    .collection
                                    .iter()
                                    .enumerate()
                                    .map(|(i, c)| map_api_comment(i, c))
                                    .collect();
                                emit_cm(BackendEvent::FeedPreviewComments {
                                    track_id,
                                    comments,
                                });
                            }
                        });
                        let Some(tc_url) = transcoding_url else {
                            continue;
                        };
                        let api_clone = api.clone();
                        let gen_clone = std::sync::Arc::clone(&feed_gen);
                        let hls_tx = feed_hls_tx.clone();
                        let ready_tx = feed_ready_tx.clone();
                        let rt_handle = rt.handle().clone();
                        rt.spawn(async move {
                            tokio::time::sleep(Duration::from_millis(140)).await;
                            if cancel.load(std::sync::atomic::Ordering::Relaxed)
                                || my_gen != gen_clone.load(std::sync::atomic::Ordering::Acquire)
                            {
                                return;
                            }
                            let stream = match api_clone.resolve_stream_url(&tc_url).await {
                                Ok(s) => s,
                                Err(_) => return,
                            };
                            if cancel.load(std::sync::atomic::Ordering::Relaxed)
                                || my_gen != gen_clone.load(std::sync::atomic::Ordering::Acquire)
                            {
                                return;
                            }
                            if is_hls || stream.url.contains(".m3u8") {
                                if let Ok((init_url, seg_urls, seg_durs_ms)) =
                                    api_clone.fetch_hls_manifest_timed(&stream.url).await
                                    && !seg_urls.is_empty()
                                {
                                    let init_bytes = match init_url {
                                        Some(u) => api_clone.fetch_bytes(&u).await.ok(),
                                        None => None,
                                    };
                                    if cancel.load(std::sync::atomic::Ordering::Relaxed)
                                        || my_gen
                                            != gen_clone.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        return;
                                    }
                                    type FeedRing = std::sync::Arc<
                                        std::sync::Mutex<
                                            std::collections::VecDeque<(usize, Vec<u8>)>,
                                        >,
                                    >;
                                    let ring: FeedRing = std::sync::Arc::new(std::sync::Mutex::new(
                                        std::collections::VecDeque::with_capacity(8),
                                    ));
                                    let total_segments = seg_urls.len();
                                    let urls = std::sync::Arc::new(seg_urls);
                                    let api_seg = api_clone.clone();
                                    let cancel_seg = std::sync::Arc::clone(&cancel);
                                    let fetch_fn = move |idx: usize| -> Option<Vec<u8>> {
                                        if idx >= total_segments
                                            || cancel_seg.load(std::sync::atomic::Ordering::Relaxed)
                                        {
                                            return None;
                                        }
                                        if let Ok(g) = ring.lock()
                                            && let Some((_, b)) = g.iter().find(|(i, _)| *i == idx)
                                        {
                                            return Some(b.clone());
                                        }
                                        let bytes = rt_handle
                                            .block_on(api_seg.fetch_bytes(&urls[idx]))
                                            .ok()?;
                                        if let Ok(mut g) = ring.lock() {
                                            while g.len() >= 8 {
                                                g.pop_front();
                                            }
                                            g.push_back((idx, bytes.clone()));
                                        }
                                        Some(bytes)
                                    };
                                    let _ = hls_tx.send((
                                        my_gen,
                                        track_id,
                                        ext,
                                        HlsSegmentStream {
                                            init_bytes,
                                            total_segments,
                                            duration_ms: dur_ms,
                                            segment_durations_ms: seg_durs_ms,
                                            fetch: Box::new(fetch_fn),
                                        },
                                        start_ratio,
                                    ));
                                }
                            } else if let Ok(bytes) = api_clone.fetch_bytes(&stream.url).await {
                                let _ = ready_tx.send((
                                    my_gen,
                                    track_id,
                                    ext,
                                    bytes,
                                    dur_ms,
                                    start_ratio,
                                ));
                            }
                        });
                    }
                    BackendCmd::SeekFeedPreview(secs) => {
                        if let Some(ref mut fa) = feed_audio {
                            let dur = (feed_duration_ms as f32 / 1000.0).max(1.0);
                            let (min_s, max_s) = if dur >= 35.0 {
                                let lo = (feed_start_ratio * dur).clamp(0.0, dur - 1.0);
                                let hi = (lo + 25.0).min(dur - 0.5).max(lo);
                                (lo, hi)
                            } else {
                                (0.0, (dur - 0.5).max(0.0))
                            };
                            let clamped = secs.clamp(min_s, max_s);
                            fa.seek((clamped / dur).clamp(0.0, 0.98));
                        }
                    }
                    BackendCmd::ToggleFeedPreview => {
                        if let Some(ref mut fa) = feed_audio {
                            let snap = fa.snapshot();
                            if snap.playing {
                                fa.pause();
                            } else {
                                fa.resume();
                            }
                            emit(BackendEvent::FeedPreviewState {
                                track_id: feed_audio_id,
                                playing: !snap.playing,
                                position_secs: snap.position_secs,
                                duration_secs: snap
                                    .duration_secs
                                    .max(feed_duration_ms as f32 / 1000.0),
                                finished: false,
                            });
                        }
                    }
                    BackendCmd::StopFeedPreview => {
                        if let Some(prev) = feed_cancel.take() {
                            prev.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        feed_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                        feed_audio_id = 0;
                        if let Some(ref mut fa) = feed_audio {
                            fa.stop();
                        }
                    }
                    BackendCmd::LoadArtwork { url } => {
                        let api_clone = api.clone();
                        let cache_clone = disk_cache.clone();
                        let sem_clone = std::sync::Arc::clone(&artwork_sem);
                        let emit_clone = emit.clone();
                        // Concurrent artwork loading (up to 6 in parallel) so covers pop in without blocking audio/UI cmds.
                        rt.spawn(async move {
                            let Ok(_permit) = sem_clone.acquire_owned().await else {
                                return;
                            };
                            let key = format!("cover:{url}");
                            let cached = cache_clone
                                .as_ref()
                                .and_then(|c| c.get(&key).ok().flatten());
                            let bytes = match cached {
                                Some(b) => Some(b),
                                None => api_clone.fetch_bytes(&url).await.ok().inspect(|b| {
                                    if let Some(ref c) = cache_clone {
                                        let _ = c.put(&key, CacheKind::Cover, b);
                                    }
                                }),
                            };
                            if let Some(bytes) = bytes {
                                emit_clone(BackendEvent::ArtworkLoaded { url, bytes });
                            } else {
                                emit_clone(BackendEvent::ArtworkFailed { url });
                            }
                        });
                    }
                    BackendCmd::PrefetchHead {
                        track_id,
                        transcoding_url,
                        ext,
                        is_hls,
                    } => {
                        if !is_hls
                            || ram_audio.iter().any(|(id, _, _)| *id == track_id)
                            || prefetch_heads.iter().any(|(id, _, _)| *id == track_id)
                            || disk_cache
                                .as_ref()
                                .is_some_and(|c| c.contains_offline(&format!("offline:{track_id}")).unwrap_or(false))
                        {
                            continue;
                        }
                        let api_cm = api.clone();
                        let emit_cm = emit.clone();
                        rt.spawn(async move {
                            if let Ok(page) = api_cm.track_comments(track_id, 25).await {
                                let comments: Vec<UiComment> = page
                                    .collection
                                    .iter()
                                    .enumerate()
                                    .map(|(i, c)| map_api_comment(i, c))
                                    .collect();
                                emit_cm(BackendEvent::FeedPreviewComments {
                                    track_id,
                                    comments,
                                });
                            }
                        });
                        let Some(tc_url) = transcoding_url else {
                            continue;
                        };
                        let api_clone = api.clone();
                        let head_clone = head_tx.clone();
                        rt.spawn(async move {
                            if let Ok(stream) = api_clone.resolve_stream_url(&tc_url).await
                                && let Ok(bytes) = api_clone.fetch_hls_head_bytes(&stream.url, 2).await
                                && !bytes.is_empty()
                            {
                                let _ = head_clone.send((track_id, ext, bytes));
                            }
                        });
                    }
                    BackendCmd::SaveDisliked(ids) => {
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_DISLIKED, &ids);
                        }
                    }
                    BackendCmd::SetOutputDevice(name) => {
                        let clean = name.filter(|s| !s.is_empty());
                        audio.set_output_device(clean.clone());
                        if let Some(ref db) = db {
                            let _ = db.set_setting_raw(
                                SETTING_AUDIO_DEVICE,
                                clean.as_deref().unwrap_or(""),
                            );
                        }
                    }
                    BackendCmd::OpenSystemBrowserSignin => {
                        #[cfg(target_os = "windows")]
                        let _ = std::process::Command::new("rundll32")
                            .args(["url.dll,FileProtocolHandler", "https://soundcloud.com/signin"])
                            .spawn();
                        #[cfg(not(target_os = "windows"))]
                        let _ = std::process::Command::new("xdg-open")
                            .arg("https://soundcloud.com/signin")
                            .spawn();
                        logger::log_info("auth", "opened soundcloud.com/signin in default browser");
                    }
                    BackendCmd::StartWebViewLogin => {
                        let helper_path = std::env::current_exe()
                            .ok()
                            .and_then(|p| p.parent().map(|dir| dir.join("rustcloud-auth.exe")));
                        let Some(path) = helper_path.filter(|p| p.exists()) else {
                            // Auto-repair missing `rustcloud-auth.exe` (e.g. after updating from v0.1.4).
                            if let Some(target_path) = std::env::current_exe()
                                .ok()
                                .and_then(|p| p.parent().map(|d| d.join("rustcloud-auth.exe")))
                            {
                                let emit_dl = emit.clone();
                                emit_dl(BackendEvent::Toast {
                                    message: "Докачиваем окно входа…".to_owned(),
                                    is_error: false,
                                });
                                std::thread::spawn(move || {
                                    let tmp_dir = std::env::temp_dir().join("rustcloud-auth-repair");
                                    let zip_path = tmp_dir.join("rustcloud-win-x64.zip");
                                    let _ = std::fs::remove_dir_all(&tmp_dir);
                                    let _ = std::fs::create_dir_all(&tmp_dir);
                                    let script = format!(
                                        "$ProgressPreference='SilentlyContinue'; \
                                         Invoke-WebRequest -Uri 'https://github.com/rustcloud-app/RustCloud/releases/latest/download/rustcloud-win-x64.zip' -OutFile '{}' -UseBasicParsing; \
                                         Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force; \
                                         Copy-Item -LiteralPath '{}' -Destination '{}' -Force",
                                        zip_path.display().to_string().replace('\'', "''"),
                                        zip_path.display().to_string().replace('\'', "''"),
                                        tmp_dir.display().to_string().replace('\'', "''"),
                                        tmp_dir
                                            .join("rustcloud-auth.exe")
                                            .display()
                                            .to_string()
                                            .replace('\'', "''"),
                                        target_path.display().to_string().replace('\'', "''"),
                                    );
                                    let mut ps = std::process::Command::new("powershell");
                                    hide_console(&mut ps);
                                    let ok = ps
                                        .args(["-NoProfile", "-Command", &script])
                                        .status()
                                        .is_ok_and(|s| s.success() && target_path.exists());
                                    let _ = std::fs::remove_dir_all(&tmp_dir);
                                    if ok {
                                        emit_dl(BackendEvent::Toast {
                                            message: "Окно входа установлено — нажмите снова".to_owned(),
                                            is_error: false,
                                        });
                                    } else {
                                        emit_dl(BackendEvent::AuthStatus {
                                            username: None,
                                            error: Some(
                                                "Не удалось докачать rustcloud-auth.exe — скачайте свежий ZIP с GitHub или вставьте токен."
                                                    .to_owned(),
                                            ),
                                        });
                                    }
                                });
                            } else {
                                emit(BackendEvent::AuthStatus {
                                    username: None,
                                    error: Some(
                                        "Окно входа недоступно — скачайте свежий ZIP с GitHub или вставьте токен."
                                            .to_owned(),
                                    ),
                                });
                            }
                            continue;
                        };
                        let tx_back = cmd_tx_self.clone();
                        let emit_clone = emit.clone();
                        std::thread::spawn(move || {
                            let Ok(out) = std::process::Command::new(&path)
                                .stdout(std::process::Stdio::piped())
                                .stderr(std::process::Stdio::null())
                                .output()
                            else {
                                emit_clone(BackendEvent::AuthStatus {
                                    username: None,
                                    error: Some("Не удалось запустить окно входа.".to_owned()),
                                });
                                return;
                            };
                            if !out.status.success() {
                                // User closed the sign-in window before finishing.
                                return;
                            }
                            let text = String::from_utf8_lossy(&out.stdout);
                            if let Some(tok) = text
                                .lines()
                                .find_map(|line| line.strip_prefix("TOKEN:"))
                                .map(str::trim)
                                .filter(|v| !v.is_empty())
                            {
                                logger::log_info("auth", "WebView2 token captured; verifying session");
                                let _ = tx_back.send(BackendCmd::ConnectOAuth {
                                    token: tok.to_owned(),
                                });
                            } else {
                                emit_clone(BackendEvent::AuthStatus {
                                    username: None,
                                    error: Some("Токен сессии не получен.".to_owned()),
                                });
                            }
                        });
                    }
                    BackendCmd::ConnectOAuth { token } => {
                        let clean = token.trim();
                        if clean.is_empty() {
                            emit(BackendEvent::AuthStatus {
                                username: None,
                                error: Some("Токен пуст".to_owned()),
                            });
                            continue;
                        }
                        api.set_oauth_token(clean);
                        match rt.block_on(api.me()) {
                            Ok(me) => {
                                if keyring.set_oauth_token(clean).is_err() {
                                    api.clear_oauth_token();
                                    emit(BackendEvent::AuthStatus {
                                        username: None,
                                        error: Some(
                                            "Ошибка записи в Диспетчер учётных данных".to_owned(),
                                        ),
                                    });
                                } else {
                                    emit(BackendEvent::AuthStatus {
                                        username: Some(me.username.clone()),
                                        error: None,
                                    });
                                    // Immediately populate sidebar profile mini-widget without restart.
                                    emit(BackendEvent::ProfileLoaded(map_api_profile(&me)));
                                    if let Ok(fids) = rt.block_on(api.my_followings_ids(200)) {
                                        emit(BackendEvent::FollowingsLoaded(fids));
                                    }
                                    emit(BackendEvent::Toast {
                                        message: format!("Вход выполнен: @{}", me.username),
                                        is_error: false,
                                    });
                                    load_user_library(&rt, &api, db.as_ref(), &emit);
                                    load_home_shelves(
                                        &rt,
                                        &api,
                                        db.as_ref(),
                                        disk_cache.as_deref(),
                                        &emit,
                                    );
                                }
                            }
                            Err(_) => {
                                api.clear_oauth_token();
                                emit(BackendEvent::AuthStatus {
                                    username: None,
                                    error: Some("Неверный токен SoundCloud".to_owned()),
                                });
                            }
                        }
                    }
                    BackendCmd::DisconnectOAuth => {
                        api.clear_oauth_token();
                        let _ = keyring.delete_oauth_token();
                        emit(BackendEvent::AuthStatus {
                            username: None,
                            error: None,
                        });
                    }
                    BackendCmd::SaveDark(dark) => {
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_DARK, &dark);
                        }
                    }
                    BackendCmd::CompleteOnboarding => {
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_ONBOARDING_DONE, &true);
                        }
                    }
                    BackendCmd::SaveWaveform(mode) => {
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_WAVEFORM, &encode_waveform(mode));
                        }
                    }
                    BackendCmd::SaveCodec(codec) => {
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_CODEC, &encode_codec(codec));
                        }
                    }
                    BackendCmd::SaveEco(enabled) => {
                        eco_enabled = enabled;
                        audio.set_eco(enabled);
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_ECO, &enabled);
                        }
                    }
                    BackendCmd::SetRuntimeEco(enabled) => {
                        eco_enabled = enabled;
                        audio.set_eco(enabled);
                    }
                    BackendCmd::SetEqPreset(preset) => {
                        audio.set_eq_preset(preset);
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_EQ, &encode_eq(preset));
                        }
                    }
                    BackendCmd::SetEqGains(gains) => {
                        audio.set_eq_gains(gains);
                        if let Some(ref db) = db {
                            let _ = db.set_setting(SETTING_EQ, &encode_eq(EqPreset::Custom));
                            let _ = db.set_setting(SETTING_EQ_GAINS, &gains);
                        }
                    }
                    BackendCmd::SetPlaying(playing) => {
                        desired_playing = playing;
                        if playing {
                            audio.resume();
                        } else {
                            audio.pause();
                        }
                    }
                    BackendCmd::SetVolume(vol) => {
                        audio.set_volume(vol);
                    }
                    BackendCmd::Seek(ratio) => {
                        audio.seek(ratio);
                    }
                    BackendCmd::PlayTrack {
                        track_id,
                        transcoding_url,
                        ext,
                        is_hls,
                        duration_sec,
                    } => {
                        // Record play in local SQLite history immediately.
                        if let Some(ref d) = db {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            let _ = d.record_play(TrackId(track_id), now, 0);
                        }
                        // Cancel any in-flight download immediately so switching tracks stays instant.
                        if let Some(prev) = active_cancel.take() {
                            prev.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        let my_gen = play_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                        desired_playing = true;
                        let dur_ms = duration_sec.saturating_mul(1000);
                        active_audio_id = track_id;
                        active_duration_ms = dur_ms;
                        preview_audio_id = 0;
                        audio.stop();

                        let offline_key = format!("offline:{track_id}");
                        let cached = disk_cache
                            .as_ref()
                            .and_then(|c| c.get_offline(&offline_key).ok().flatten())
                            .or_else(|| {
                                ram_audio
                                    .iter()
                                    .find(|(id, _, _)| *id == track_id)
                                    .map(|(_, _, b)| b.clone())
                            });
                        if let Some(bytes) = cached {
                            let _ = ready_tx.send((my_gen, track_id, ext, bytes, dur_ms, false));
                            continue;
                        }
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        active_cancel = Some(std::sync::Arc::clone(&cancel));
                        let api_clone = api.clone();
                        let ready_clone = ready_tx.clone();
                        let hls_tx = hls_ready_tx.clone();
                        let emit_clone = emit.clone();
                        let gen_clone = std::sync::Arc::clone(&play_gen);
                        let rt_handle = rt.handle().clone();
                        rt.spawn(async move {
                            // If a saved local-playlist track has no transcoding URL, fetch it live.
                            let mut effective_url = transcoding_url;
                            let mut effective_hls = is_hls;
                            let mut effective_ext = ext;
                            if effective_url.is_none()
                                && let Ok(full) = api_clone.track(track_id).await
                                && let Some(tc) = full.preferred_transcoding(false)
                            {
                                effective_url = Some(tc.url.clone());
                                effective_hls = tc.format.protocol == "hls";
                                effective_ext = if tc.format.mime_type.contains("mpeg")
                                    || tc.preset.contains("mp3")
                                {
                                    "mp3".to_owned()
                                } else if tc.format.mime_type.contains("mp4")
                                    || tc.preset.contains("aac")
                                {
                                    "mp4".to_owned()
                                } else {
                                    "ogg".to_owned()
                                };
                            }
                            let Some(tc_url) = effective_url else {
                                logger::log_error(
                                    "stream",
                                    &format!("track {track_id} has no playable transcoding_url"),
                                );
                                emit_clone(BackendEvent::Status(LiveStatus::Error(
                                    "поток недоступен".to_owned(),
                                )));
                                return;
                            };
                            let is_hls = effective_hls;
                            let ext = effective_ext;
                            let mut resolved = api_clone.resolve_stream_url(&tc_url).await;
                            if matches!(resolved, Err(rustcloud_api::ApiError::Unauthorized))
                                && api_clone.bootstrap_guest_client_id().await.is_ok()
                            {
                                resolved = api_clone.resolve_stream_url(&tc_url).await;
                            }
                            if cancel.load(std::sync::atomic::Ordering::Relaxed)
                                || my_gen != gen_clone.load(std::sync::atomic::Ordering::Acquire)
                            {
                                return;
                            }
                            let stream = match resolved {
                                Ok(s) => s,
                                Err(err) => {
                                    logger::log_error(
                                        "stream",
                                        &format!("resolve failed for {track_id}: {err}"),
                                    );
                                    emit_clone(BackendEvent::Status(LiveStatus::Error(
                                        "поток недоступен".to_owned(),
                                    )));
                                    return;
                                }
                            };
                            let hls_mode = is_hls || stream.url.contains(".m3u8");
                            if hls_mode {
                                match api_clone.fetch_hls_manifest_timed(&stream.url).await {
                                    Ok((init_url, seg_urls, seg_durs_ms)) if !seg_urls.is_empty() => {
                                        let init_bytes = match init_url {
                                            Some(u) => api_clone.fetch_bytes(&u).await.ok(),
                                            None => None,
                                        };
                                        if cancel.load(std::sync::atomic::Ordering::Relaxed)
                                            || my_gen
                                                != gen_clone
                                                    .load(std::sync::atomic::Ordering::Acquire)
                                        {
                                            return;
                                        }
                                        // Bounded ring buffer of at most 16 segments (~3.2 MB RAM, 0 SSD writes)
                                        // so scrubbing across typical 2-3 min tracks hits RAM instead of re-downloading.
                                        const HLS_RING_CAP: usize = 16;
                                        type SegmentRing = std::sync::Arc<
                                            std::sync::Mutex<
                                                std::collections::VecDeque<(usize, Vec<u8>)>,
                                            >,
                                        >;
                                        let ring: SegmentRing = std::sync::Arc::new(
                                            std::sync::Mutex::new(
                                                std::collections::VecDeque::with_capacity(
                                                    HLS_RING_CAP,
                                                ),
                                            ),
                                        );
                                        let total_segments = seg_urls.len();
                                        let urls = std::sync::Arc::new(seg_urls);
                                        let api_seg = api_clone.clone();
                                        let cancel_seg = std::sync::Arc::clone(&cancel);
                                        let fetch_fn = move |idx: usize| -> Option<Vec<u8>> {
                                            if idx >= total_segments
                                                || cancel_seg
                                                    .load(std::sync::atomic::Ordering::Relaxed)
                                            {
                                                return None;
                                            }
                                            if let Ok(g) = ring.lock()
                                                && let Some((_, b)) =
                                                    g.iter().find(|(i, _)| *i == idx)
                                            {
                                                let found = b.clone();
                                                drop(g);
                                                // Prefetch next 2 segments into the ring window quietly.
                                                for next in (idx + 1)..=(idx + 2).min(total_segments - 1) {
                                                    let already = ring
                                                        .lock()
                                                        .is_ok_and(|r| r.iter().any(|(i, _)| *i == next));
                                                    if !already {
                                                        let u = urls[next].clone();
                                                        let a = api_seg.clone();
                                                        let r_ref = std::sync::Arc::clone(&ring);
                                                        let c_ref = std::sync::Arc::clone(&cancel_seg);
                                                        rt_handle.spawn(async move {
                                                            if c_ref.load(std::sync::atomic::Ordering::Relaxed) {
                                                                return;
                                                            }
                                                            if let Ok(bytes) = a.fetch_bytes(&u).await
                                                                && let Ok(mut g) = r_ref.lock()
                                                                && !g.iter().any(|(i, _)| *i == next)
                                                            {
                                                                while g.len() >= HLS_RING_CAP {
                                                                    g.pop_front();
                                                                }
                                                                g.push_back((next, bytes));
                                                            }
                                                        });
                                                    }
                                                }
                                                return Some(found);
                                            }
                                            let url = urls[idx].clone();
                                            let bytes = rt_handle
                                                .block_on(api_seg.fetch_bytes(&url))
                                                .ok()?;
                                            if let Ok(mut g) = ring.lock() {
                                                while g.len() >= HLS_RING_CAP {
                                                    g.pop_front();
                                                }
                                                g.push_back((idx, bytes.clone()));
                                            }
                                            // Warm next 2 segments ahead on background Tokio pool.
                                            for next in (idx + 1)..=(idx + 2).min(total_segments - 1) {
                                                let u = urls[next].clone();
                                                let a = api_seg.clone();
                                                let r_ref = std::sync::Arc::clone(&ring);
                                                let c_ref = std::sync::Arc::clone(&cancel_seg);
                                                rt_handle.spawn(async move {
                                                    if c_ref.load(std::sync::atomic::Ordering::Relaxed) {
                                                        return;
                                                    }
                                                    if let Ok(b) = a.fetch_bytes(&u).await
                                                        && let Ok(mut g) = r_ref.lock()
                                                        && !g.iter().any(|(i, _)| *i == next)
                                                    {
                                                        while g.len() >= HLS_RING_CAP {
                                                            g.pop_front();
                                                        }
                                                        g.push_back((next, b));
                                                    }
                                                });
                                            }
                                            Some(bytes)
                                        };
                                        logger::log_info(
                                            "stream",
                                            &format!(
                                                "streaming HLS track {track_id} ({ext}, {total_segments} segs, ring<={HLS_RING_CAP}, dur={}ms)",
                                                dur_ms
                                            ),
                                        );
                                        let _ = hls_tx.send((
                                            my_gen,
                                            track_id,
                                            ext,
                                            HlsSegmentStream {
                                                init_bytes,
                                                total_segments,
                                                duration_ms: dur_ms,
                                                segment_durations_ms: seg_durs_ms,
                                                fetch: Box::new(fetch_fn),
                                            },
                                        ));
                                        return;
                                    }
                                    Ok(_) => {}
                                    Err(err) => {
                                        logger::log_error(
                                            "stream",
                                            &format!("hls manifest failed for {track_id}: {err}"),
                                        );
                                    }
                                }
                            }
                            let downloaded = api_clone.fetch_bytes(&stream.url).await;
                            if cancel.load(std::sync::atomic::Ordering::Relaxed)
                                || my_gen != gen_clone.load(std::sync::atomic::Ordering::Acquire)
                            {
                                return;
                            }
                            match downloaded {
                                Ok(bytes) => {
                                    logger::log_info(
                                        "stream",
                                        &format!(
                                            "downloaded track {track_id} ({ext}, {} bytes)",
                                            bytes.len()
                                        ),
                                    );
                                    let _ = ready_clone
                                        .send((my_gen, track_id, ext, bytes, dur_ms, true));
                                }
                                Err(err) => {
                                    logger::log_error(
                                        "stream",
                                        &format!("download failed for {track_id}: {err}"),
                                    );
                                    emit_clone(BackendEvent::Status(LiveStatus::Error(
                                        "ошибка загрузки аудио".to_owned(),
                                    )));
                                }
                            }
                        });
                    }
                    BackendCmd::StartWave {
                        mood,
                        seed_track_id,
                    } => {
                        let fetched = if mood == WaveMood::MyWave
                            && let Some(seed) = seed_track_id
                        {
                            rt.block_on(api.related_tracks(seed, 24)).ok()
                        } else if !mood.search_hint().is_empty() {
                            rt.block_on(api.search_tracks(mood.search_hint(), 24))
                                .ok()
                                .map(|p| p.collection)
                        } else {
                            rt.block_on(api.trending_tracks(None, 24))
                                .ok()
                                .map(|p| p.collection)
                        };
                        if let Some(raw) = fetched {
                            let tracks =
                                map_and_cache_tracks(db.as_ref(), disk_cache.as_deref(), &raw);
                            if !tracks.is_empty() {
                                logger::log_info(
                                    "wave",
                                    &format!(
                                        "loaded {} tracks for '{}'",
                                        tracks.len(),
                                        mood.label()
                                    ),
                                );
                                emit(BackendEvent::WaveLoaded { mood, tracks });
                            }
                        }
                    }
                    BackendCmd::ToggleOffline(track) => {
                        let Some(ref cache) = disk_cache else {
                            continue;
                        };
                        let off_key = format!("offline:{}", track.id);
                        if cache.contains_offline(&off_key).unwrap_or(false) {
                            let _ = cache.remove_offline(&off_key);
                            if let Some(ref d) = db {
                                let _ = d.delete_offline_download(TrackId(track.id));
                                emit(BackendEvent::OfflineListLoaded(load_offline_list(Some(d))));
                                emit(BackendEvent::OfflineTracksLoaded(load_offline_tracks(
                                    Some(d),
                                )));
                            }
                            emit(BackendEvent::OfflineChanged {
                                track_id: track.id,
                                offline: false,
                            });
                            emit(BackendEvent::Toast {
                                message: "Трек удалён из офлайна".to_owned(),
                                is_error: false,
                            });
                            continue;
                        }
                        let cache_key = format!("audio:{}", track.id);
                        if let Some(bytes) = cache.get(&cache_key).ok().flatten() {
                            let _ = offline_done_tx.send((track, Some(bytes)));
                        } else if let Some(tc_url) = track.transcoding_url.clone() {
                            let api_clone = api.clone();
                            let off_tx = offline_done_tx.clone();
                            let is_hls = track.is_hls;
                            rt.spawn(async move {
                                let bytes_opt = match api_clone.resolve_stream_url(&tc_url).await {
                                    Ok(stream) => {
                                        if is_hls || stream.url.contains(".m3u8") {
                                            api_clone.fetch_hls_audio(&stream.url).await.ok()
                                        } else {
                                            api_clone.fetch_bytes(&stream.url).await.ok()
                                        }
                                    }
                                    Err(_) => None,
                                };
                                let _ = off_tx.send((track, bytes_opt));
                            });
                        } else {
                            let _ = offline_done_tx.send((track, None));
                        }
                    }
                    BackendCmd::SetLiked { track, liked } => {
                        if let Some(ref db) = db {
                            let mut rec =
                                TrackRecord::new(TrackId(track.id), &track.title, &track.artist);
                            rec.artist_id = track.artist_id;
                            rec.duration_sec = track.duration_sec;
                            rec.artwork_url = track.artwork_url;
                            rec.stream_url = track.transcoding_url;
                            rec.waveform_url = track.waveform_url;
                            rec.permalink_url = track.permalink_url;
                            let _ = db.upsert_track(&rec);
                            let _ = db.set_liked(TrackId(track.id), liked, 0);
                            if !api.has_oauth_token() || !liked {
                                save_local_like_id(db, track.id, liked);
                                emit(BackendEvent::LocalLikesLoaded(load_local_likes(Some(db))));
                            }
                        }
                        if api.has_oauth_token() {
                            let api_clone = api.clone();
                            let tid = track.id;
                            let fb_tx = like_fallback_tx.clone();
                            rt.spawn(async move {
                                let res = if liked {
                                    api_clone.like_track(tid).await
                                } else {
                                    api_clone.unlike_track(tid).await
                                };
                                if let Err(err) = res {
                                    logger::log_error(
                                        "like",
                                        &format!(
                                            "{} failed for {tid} (kept locally): {err}",
                                            if liked { "like" } else { "unlike" }
                                        ),
                                    );
                                    let _ = fb_tx.send((tid, liked));
                                }
                            });
                        }
                    }
                    BackendCmd::LoadPlaylist { playlist_id } => {
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        rt.spawn(async move {
                            match api_clone.playlist(playlist_id).await {
                                Ok(pl) => {
                                    let mut raw = pl.tracks;
                                    let needs_hydrate =
                                        !raw.is_empty() && raw.iter().any(|t| !t.is_playable());
                                    if needs_hydrate {
                                        let ids: Vec<u64> =
                                            raw.iter().take(40).map(|t| t.id).collect();
                                        if let Ok(full) = api_clone.tracks_by_ids(&ids).await {
                                            raw = reorder_tracks_by_ids(&ids, full);
                                        }
                                    }
                                    let tracks: Vec<UiTrack> = raw
                                        .iter()
                                        .filter(|t| t.is_playable())
                                        .enumerate()
                                        .map(|(i, t)| map_api_track(i, t, false))
                                        .collect();
                                    let first_track = tracks.first().cloned();
                                    let artwork_url = pl
                                        .artwork_url
                                        .as_deref()
                                        .or_else(|| {
                                            first_track
                                                .as_ref()
                                                .and_then(|t| t.artwork_url.as_deref())
                                        })
                                        .map(|u| upgrade_artwork_url(u, "t300x300"));
                                    let accent_hex = ART_FALLBACK_COLORS
                                        [(playlist_id as usize) % ART_FALLBACK_COLORS.len()];
                                    emit_clone(BackendEvent::PlaylistLoaded(Box::new(UiMix {
                                        tag: "Плейлист".to_owned(),
                                        title: pl.title,
                                        subtitle: if pl.user.username.is_empty() {
                                            "Ваш плейлист".to_owned()
                                        } else {
                                            pl.user.username
                                        },
                                        owner_id: (pl.user.id > 0).then_some(pl.user.id),
                                        bg_hex: 0x1A1816,
                                        accent_hex,
                                        artwork_url,
                                        first_track,
                                        tracks,
                                    })));
                                }
                                Err(err) => {
                                    logger::log_error(
                                        "playlist",
                                        &format!("load playlist {playlist_id} failed: {err}"),
                                    );
                                }
                            }
                        });
                    }
                    BackendCmd::LoadArtist { req_id, user_id } => {
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        rt.spawn(async move {
                            let (user_res, tracks_res, pls_res) = tokio::join!(
                                api_clone.user(user_id),
                                api_clone.user_tracks(user_id, 24),
                                api_clone.user_playlists(user_id, 12),
                            );
                            let user = match user_res {
                                Ok(u) => u,
                                Err(err) => {
                                    logger::log_error(
                                        "artist",
                                        &format!("load user {user_id} failed: {err}"),
                                    );
                                    return;
                                }
                            };
                            let mut raw_tracks: Vec<ApiTrack> = tracks_res
                                .map(|p| {
                                    p.collection
                                        .into_iter()
                                        .filter(|t| t.is_playable())
                                        .collect()
                                })
                                .unwrap_or_default();
                            let tracks: Vec<UiTrack> = raw_tracks
                                .iter()
                                .enumerate()
                                .map(|(i, t)| map_api_track(i, t, false))
                                .collect();
                            raw_tracks.sort_by_key(|t| {
                                std::cmp::Reverse(t.playback_count.unwrap_or(0))
                            });
                            let popular_tracks: Vec<UiTrack> = raw_tracks
                                .iter()
                                .enumerate()
                                .map(|(i, t)| map_api_track(i, t, false))
                                .collect();
                            let playlists: Vec<UiPlaylist> = pls_res
                                .map(|p| p.collection.iter().map(map_api_playlist).collect())
                                .unwrap_or_default();
                            emit_clone(BackendEvent::ArtistLoaded {
                                req_id,
                                artist: Box::new(map_api_artist(
                                    &user,
                                    tracks,
                                    popular_tracks,
                                    playlists,
                                )),
                            });
                        });
                    }
                    BackendCmd::FetchLyrics {
                        track_id,
                        artist,
                        title,
                        duration_sec,
                        community_sync,
                    } => {
                        let dur_ms = duration_sec.saturating_mul(1000);
                        if let Some(ref d) = db
                            && let Ok(Some((src, _synced, raw))) = d.get_lyrics(TrackId(track_id))
                        {
                            let doc = parse_lrc(&raw, &src, dur_ms);
                            if !doc.lines.is_empty() {
                                emit(BackendEvent::LyricsUpdated {
                                    track_id,
                                    status: LyricsStatus::Ready(doc),
                                });
                                continue;
                            }
                        }
                        let local_lrc = dir.join("lyrics").join(lrc_filename(&artist, &title));
                        if let Ok(raw) = std::fs::read_to_string(&local_lrc) {
                            let doc = parse_lrc(&raw, "user", dur_ms);
                            if !doc.lines.is_empty() {
                                persist_lyrics_doc(db.as_ref(), &dir, track_id, &doc, None);
                                emit(BackendEvent::LyricsUpdated {
                                    track_id,
                                    status: LyricsStatus::Ready(doc),
                                });
                                continue;
                            }
                        }
                        emit(BackendEvent::LyricsUpdated {
                            track_id,
                            status: LyricsStatus::Loading,
                        });
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        let save_tx = lyrics_save_tx.clone();
                        rt.spawn(async move {
                            let found = if community_sync {
                                api_clone
                                    .fetch_community_lrc(track_id, duration_sec)
                                    .await
                            } else {
                                None
                            };
                            let found = match found {
                                Some(doc) => Some(doc),
                                None => {
                                    api_clone
                                        .fetch_lyrics(&artist, &title, duration_sec)
                                        .await
                                }
                            };
                            match found {
                                Some(doc) => {
                                    let _ = save_tx.send((track_id, doc.clone()));
                                    emit_clone(BackendEvent::LyricsUpdated {
                                        track_id,
                                        status: LyricsStatus::Ready(doc),
                                    });
                                }
                                None => {
                                    emit_clone(BackendEvent::LyricsUpdated {
                                        track_id,
                                        status: LyricsStatus::NotFound,
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::ResetLyricsToLrclib {
                        track_id,
                        artist,
                        title,
                        duration_sec,
                    } => {
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        let save_tx = lyrics_save_tx.clone();
                        rt.spawn(async move {
                            match api_clone
                                .fetch_lrclib_lyrics(&artist, &title, duration_sec)
                                .await
                            {
                                Some(doc) => {
                                    let _ = save_tx.send((track_id, doc.clone()));
                                    emit_clone(BackendEvent::LyricsUpdated {
                                        track_id,
                                        status: LyricsStatus::Ready(doc),
                                    });
                                    logger::log_info(
                                        "lyrics",
                                        &format!("reset lyrics from lrclib.net for {track_id}"),
                                    );
                                }
                                None => {
                                    logger::log_info(
                                        "lyrics",
                                        &format!(
                                            "lrclib.net returned no match for reset of {track_id} (kept current lyrics)"
                                        ),
                                    );
                                }
                            }
                        });
                    }
                    BackendCmd::CancelTranscribe => {
                        if let Some(flag) = transcribe_cancel.take() {
                            flag.store(true, std::sync::atomic::Ordering::Release);
                        }
                    }
                    BackendCmd::HydrateLocalPlaylist {
                        playlist_id,
                        track_ids,
                    } => {
                        if track_ids.is_empty() {
                            continue;
                        }
                        let api_clone = api.clone();
                        let htx = hydrate_tx.clone();
                        rt.spawn(async move {
                            match api_clone.tracks_by_ids(&track_ids).await {
                                Ok(full) if !full.is_empty() => {
                                    let _ = htx.send((playlist_id, full));
                                }
                                Ok(_) => logger::log_error(
                                    "playlist",
                                    &format!("hydrate returned 0 tracks for playlist {playlist_id}"),
                                ),
                                Err(err) => logger::log_error(
                                    "playlist",
                                    &format!("hydrate failed for playlist {playlist_id}: {err}"),
                                ),
                            }
                        });
                    }
                    BackendCmd::SaveLyrics {
                        track_id,
                        artist,
                        title,
                        doc,
                    } => {
                        persist_lyrics_doc(
                            db.as_ref(),
                            &dir,
                            track_id,
                            &doc,
                            Some((&artist, &title)),
                        );
                    }
                    BackendCmd::ClearLyricsCache => {
                        if let Some(ref d) = db {
                            let _ = d.clear_lyrics_cache();
                        }
                        emit(BackendEvent::LyricsCacheCleared);
                    }
                    BackendCmd::DeleteLyricsCache {
                        track_id,
                        artist,
                        title,
                    } => {
                        if let Some(ref d) = db {
                            let _ = d.delete_lyrics(TrackId(track_id));
                        }
                        let file_path = dir.join("lyrics").join(lrc_filename(&artist, &title));
                        let _ = std::fs::remove_file(&file_path);
                        emit(BackendEvent::LyricsUpdated {
                            track_id,
                            status: LyricsStatus::NotFound,
                        });
                        emit(BackendEvent::Toast {
                            message: "Кэш .lrc удалён".to_owned(),
                            is_error: false,
                        });
                    }
                    BackendCmd::ClearHistory => {
                        if let Some(ref d) = db {
                            let _ = d.clear_history();
                        }
                        emit(BackendEvent::HistoryLoaded(Vec::new()));
                    }
                    BackendCmd::SetFollowing { user_id, following } => {
                        if let Some(ref d) = db {
                            let mut ids = d
                                .get_setting::<Vec<u64>>(SETTING_LOCAL_FOLLOWED_IDS)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            if following {
                                if !ids.contains(&user_id) {
                                    ids.push(user_id);
                                }
                            } else {
                                ids.retain(|&id| id != user_id);
                            }
                            let _ = d.set_setting(SETTING_LOCAL_FOLLOWED_IDS, &ids);
                        }
                        emit(BackendEvent::FollowChanged { user_id, following });
                        if api.has_oauth_token() {
                            let api_clone = api.clone();
                            rt.spawn(async move {
                                let res = if following {
                                    api_clone.follow_user(user_id).await
                                } else {
                                    api_clone.unfollow_user(user_id).await
                                };
                                match res {
                                    Ok(()) => {
                                        logger::log_info(
                                            "follow",
                                            &format!("user {user_id} following={following}"),
                                        );
                                    }
                                    Err(err) => {
                                        // Keep local follow persisted instead of rolling back on SC 403/404.
                                        let detail = api_clone
                                            .last_error_detail()
                                            .map(|d| format!(" [{d}]"))
                                            .unwrap_or_default();
                                        logger::log_error(
                                            "follow",
                                            &format!(
                                                "remote follow failed for {user_id} (kept locally): {err}{detail}"
                                            ),
                                        );
                                    }
                                }
                            });
                        }
                    }
                    BackendCmd::ConnectOAuthFromClipboard => {
                        #[cfg(target_os = "windows")]
                        let raw = {
                            let mut cmd = std::process::Command::new("powershell");
                            hide_console(&mut cmd);
                            cmd.args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
                                .stderr(std::process::Stdio::null())
                                .output()
                                .ok()
                                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                                .unwrap_or_default()
                        };
                        #[cfg(not(target_os = "windows"))]
                        let raw = String::new();
                        let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
                        let cleaned = trimmed
                            .strip_prefix("oauth_token=")
                            .unwrap_or(trimmed)
                            .trim()
                            .to_owned();
                        if cleaned.is_empty() {
                            emit(BackendEvent::AuthStatus {
                                username: None,
                                error: Some("Буфер обмена пуст — скопируйте oauth_token.".to_owned()),
                            });
                            continue;
                        }
                        if cleaned.len() < 12 || cleaned.chars().any(char::is_whitespace) {
                            emit(BackendEvent::AuthStatus {
                                username: None,
                                error: Some("В буфере не похоже на oauth_token (ожидается 2-...).".to_owned()),
                            });
                            continue;
                        }
                        let _ = cmd_tx_self.send(BackendCmd::ConnectOAuth { token: cleaned });
                    }
                    BackendCmd::ExportLyrics {
                        artist,
                        title,
                        raw_lrc,
                    } => {
                        let out_dir = dir.join("lyrics");
                        let file_name = lrc_filename(&artist, &title);
                        let emit_clone = emit.clone();
                        std::thread::spawn(move || {
                            let _ = std::fs::create_dir_all(&out_dir);
                            let Some(path) = pick_lrc_dialog(true, &out_dir, Some(&file_name))
                            else {
                                return;
                            };
                            let tmp = path.with_extension("lrc.tmp");
                            let res = std::fs::write(&tmp, raw_lrc.as_bytes())
                                .and_then(|()| std::fs::rename(&tmp, &path));
                            match res {
                                Ok(()) => {
                                    logger::log_info(
                                        "lyrics",
                                        &format!("exported lyrics to {}", path.display()),
                                    );
                                    emit_clone(BackendEvent::Toast {
                                        message: "Файл .lrc экспортирован".to_owned(),
                                        is_error: false,
                                    });
                                }
                                Err(err) => {
                                    let _ = std::fs::remove_file(&tmp);
                                    logger::log_error(
                                        "lyrics",
                                        &format!("export failed for {}: {err}", path.display()),
                                    );
                                    emit_clone(BackendEvent::Toast {
                                        message: "Не удалось сохранить .lrc".to_owned(),
                                        is_error: true,
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::ImportLyrics {
                        track_id,
                        artist,
                        title,
                        duration_sec,
                    } => {
                        let lyrics_root = dir.clone();
                        let save_tx = lyrics_save_tx.clone();
                        let emit_clone = emit.clone();
                        std::thread::spawn(move || {
                            let init_dir = lyrics_root.join("lyrics");
                            let _ = std::fs::create_dir_all(&init_dir);
                            let Some(path) = pick_lrc_dialog(false, &init_dir, None) else {
                                return;
                            };
                            match std::fs::read_to_string(&path) {
                                Ok(raw) => {
                                    let doc = parse_lrc(
                                        &raw,
                                        "user",
                                        duration_sec.saturating_mul(1000),
                                    );
                                    if doc.lines.is_empty() {
                                        logger::log_error(
                                            "lyrics",
                                            &format!("imported file is empty: {}", path.display()),
                                        );
                                        return;
                                    }
                                    let formatted = if doc.synced {
                                        rustcloud_core::format_lrc_lines(&doc.lines, true)
                                    } else {
                                        doc.raw_lrc.clone()
                                    };
                                    if let Err(err) =
                                        write_lrc_file(&lyrics_root, &artist, &title, &formatted)
                                    {
                                        logger::log_error(
                                            "lyrics",
                                            &format!("import disk copy failed: {err}"),
                                        );
                                    }
                                    let _ = save_tx.send((track_id, doc.clone()));
                                    emit_clone(BackendEvent::LyricsUpdated {
                                        track_id,
                                        status: LyricsStatus::Ready(doc),
                                    });
                                    emit_clone(BackendEvent::Toast {
                                        message: "Текст .lrc импортирован".to_owned(),
                                        is_error: false,
                                    });
                                    logger::log_info(
                                        "lyrics",
                                        &format!("imported lyrics from {}", path.display()),
                                    );
                                }
                                Err(err) => logger::log_error(
                                    "lyrics",
                                    &format!("import read failed for {}: {err}", path.display()),
                                ),
                            }
                        });
                    }
                    BackendCmd::DownloadWhisper(model) => {
                        let models_dir = dir.join("models");
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        let whisper_choice = if model == WhisperModel::GigaAmV3 {
                            WhisperModel::Turbo
                        } else {
                            model
                        };
                        emit(BackendEvent::WhisperStatus {
                            installed: find_whisper_cli(&models_dir).is_some(),
                            downloading: true,
                            progress: 0.03,
                            note: Some(format!("Загрузка {}...", whisper_choice.filename())),
                        });
                        rt.spawn(async move {
                            match download_whisper_bundle(
                                &api_clone,
                                &models_dir,
                                whisper_choice,
                                &emit_clone,
                            )
                            .await
                            {
                                Ok(()) => {
                                    let found = find_whisper_cli(&models_dir);
                                    let note = found.as_ref().and_then(|(_, m)| {
                                        m.file_name()
                                            .map(|n| format!("Модель: {}", n.to_string_lossy()))
                                    });
                                    emit_clone(BackendEvent::WhisperStatus {
                                        installed: found.is_some(),
                                        downloading: false,
                                        progress: 1.0,
                                        note,
                                    });
                                }
                                Err(err) => {
                                    logger::log_error("whisper", &err);
                                    emit_clone(BackendEvent::WhisperStatus {
                                        installed: find_whisper_cli(&models_dir).is_some(),
                                        downloading: false,
                                        progress: 0.0,
                                        note: Some(err),
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::DownloadGigaAm => {
                        let models_dir = dir.join("models");
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        emit(BackendEvent::GigaAmStatus {
                            installed: find_gigaam_cli(&models_dir).is_some(),
                            downloading: true,
                            progress: 0.03,
                            note: Some("Загрузка GigaAM v3 INT8...".to_owned()),
                        });
                        rt.spawn(async move {
                            let ec = emit_clone.clone();
                            let md_cb = models_dir.clone();
                            let res =
                                download_gigaam_bundle(&api_clone, &models_dir, &move |ev| {
                                    if let BackendEvent::WhisperStatus {
                                        downloading,
                                        progress,
                                        note,
                                        ..
                                    } = ev
                                    {
                                        ec(BackendEvent::GigaAmStatus {
                                            installed: find_gigaam_cli(&md_cb).is_some(),
                                            downloading,
                                            progress,
                                            note,
                                        });
                                    }
                                })
                                .await;
                            match res {
                                Ok(()) => {
                                    let installed = find_gigaam_cli(&models_dir).is_some();
                                    emit_clone(BackendEvent::GigaAmStatus {
                                        installed,
                                        downloading: false,
                                        progress: if installed { 1.0 } else { 0.0 },
                                        note: installed
                                            .then(|| "Модель: GigaAM v3 INT8".to_owned()),
                                    });
                                }
                                Err(err) => {
                                    logger::log_error("gigaam", &err);
                                    emit_clone(BackendEvent::GigaAmStatus {
                                        installed: find_gigaam_cli(&models_dir).is_some(),
                                        downloading: false,
                                        progress: 0.0,
                                        note: Some(err),
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::UpdateMediaMetadata {
                        title,
                        artist,
                        playing,
                    } => {
                        if let Some(ref bridge) = media_bridge {
                            bridge.set_metadata(rustcloud_platform::MediaMetadata {
                                title,
                                artist,
                                playing,
                            });
                        }
                    }
                    BackendCmd::SetMediaKeysEnabled(enabled) => {
                        if let Some(ref bridge) = media_bridge {
                            bridge.set_hotkeys_enabled(enabled);
                        }
                    }
                    BackendCmd::CheckUpdates => {
                        let api_upd = api.clone();
                        let emit_upd = emit.clone();
                        rt.spawn(async move {
                            emit_upd(BackendEvent::UpdateAvailable(
                                check_github_update(&api_upd).await,
                            ));
                        });
                    }
                    BackendCmd::DownloadUpdate(info) => {
                        let emit_upd = emit.clone();
                        let upd_dir = dir.join("updates");
                        rt.spawn(async move {
                            match download_and_verify_update(&info, &upd_dir, &emit_upd).await {
                                Ok(zip_path) => emit_upd(BackendEvent::UpdateProgress {
                                    progress: 1.0,
                                    done_path: Some(zip_path),
                                    error: None,
                                }),
                                Err(err) => {
                                    logger::log_error("updater", &err);
                                    emit_upd(BackendEvent::UpdateProgress {
                                        progress: 0.0,
                                        done_path: None,
                                        error: Some(err),
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::InstallUpdate(zip_path) => {
                        if let Err(err) = launch_update_swap(&zip_path) {
                            logger::log_error("updater", &err);
                            emit(BackendEvent::UpdateProgress {
                                progress: 0.0,
                                done_path: None,
                                error: Some(err),
                            });
                        } else {
                            std::process::exit(0);
                        }
                    }
                    BackendCmd::DownloadVocalSep => {
                        let models_dir = dir.join("models");
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        emit(BackendEvent::VocalSepStatus {
                            installed: find_vocal_sep_cli(&models_dir).is_some(),
                            downloading: true,
                            progress: 0.03,
                            note: Some("Загрузка UVR модели...".to_owned()),
                        });
                        rt.spawn(async move {
                            match download_vocal_sep_bundle(&api_clone, &models_dir, &emit_clone)
                                .await
                            {
                                Ok(()) => {
                                    let installed = find_vocal_sep_cli(&models_dir).is_some();
                                    emit_clone(BackendEvent::VocalSepStatus {
                                        installed,
                                        downloading: false,
                                        progress: if installed { 1.0 } else { 0.0 },
                                        note: installed
                                            .then(|| "Установлено: UVR_MDXNET_1_9703".to_owned()),
                                    });
                                }
                                Err(err) => {
                                    logger::log_error("vocal-sep", &err);
                                    emit_clone(BackendEvent::VocalSepStatus {
                                        installed: find_vocal_sep_cli(&models_dir).is_some(),
                                        downloading: false,
                                        progress: 0.0,
                                        note: Some(err),
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::StartTranscribe {
                        track_id,
                        duration_sec,
                        lang,
                        align_plain,
                        use_gigaam,
                        use_vocal_sep,
                    } => {
                        if let Some(flag) = transcribe_cancel.take() {
                            flag.store(true, std::sync::atomic::Ordering::Release);
                        }
                        let models_dir = dir.join("models");
                        let chosen_gigaam = if use_gigaam {
                            find_gigaam_cli(&models_dir)
                        } else {
                            None
                        };
                        let chosen_whisper = if chosen_gigaam.is_none() {
                            find_whisper_cli(&models_dir)
                        } else {
                            None
                        };
                        // If Whisper was requested and absent, allow an installed GigaAM bundle to run.
                        let chosen_gigaam = chosen_gigaam.or_else(|| {
                            if chosen_whisper.is_none() {
                                find_gigaam_cli(&models_dir)
                            } else {
                                None
                            }
                        });
                        if chosen_gigaam.is_none() && chosen_whisper.is_none() {
                            emit(BackendEvent::LyricsUpdated {
                                track_id,
                                status: LyricsStatus::NoModel,
                            });
                            continue;
                        }
                        let audio_path = db
                            .as_ref()
                            .and_then(|d| d.get_offline_download(TrackId(track_id)).ok().flatten())
                            .and_then(|rec| rec.file_path)
                            .map(PathBuf::from)
                            .filter(|p| p.exists());
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        transcribe_cancel = Some(std::sync::Arc::clone(&cancel));
                        let emit_clone = emit.clone();
                        let save_tx = lyrics_save_tx.clone();
                        emit(BackendEvent::LyricsUpdated {
                            track_id,
                            status: LyricsStatus::Transcribing {
                                progress: 0.02,
                                lines: Vec::new(),
                            },
                        });
                        let sep_cli = use_vocal_sep
                            .then(|| find_vocal_sep_cli(&models_dir))
                            .flatten();
                        if let Some(local_path) = audio_path {
                            let plain_clone = align_plain.clone();
                            std::thread::spawn(move || {
                                let (work_path, del_work) = if let Some((s_bin, s_mod)) = sep_cli {
                                    separate_vocals_if_possible(
                                        track_id, &s_bin, &s_mod, &local_path,
                                    )
                                    .map(|p| (p, true))
                                    .unwrap_or((local_path, false))
                                } else {
                                    (local_path, false)
                                };
                                if let Some((bin, model, tokens)) = chosen_gigaam {
                                    run_gigaam_worker(
                                        track_id,
                                        duration_sec,
                                        bin,
                                        model,
                                        tokens,
                                        plain_clone,
                                        work_path,
                                        del_work,
                                        cancel,
                                        emit_clone,
                                        save_tx,
                                    );
                                } else if let Some((bin, model)) = chosen_whisper {
                                    run_whisper_worker(
                                        track_id,
                                        duration_sec,
                                        bin,
                                        model,
                                        lang,
                                        plain_clone,
                                        work_path,
                                        del_work,
                                        cancel,
                                        emit_clone,
                                        save_tx,
                                    );
                                }
                            });
                        } else {
                            // Stream track to a temporary WAV/MP3/OGG file, transcribe, then delete.
                            let api_clone = api.clone();
                            let ram_hit = ram_audio
                                .iter()
                                .find(|(id, _, _)| *id == track_id)
                                .map(|(_, ext, b)| (ext.clone(), b.clone()));
                            rt.spawn(async move {
                                let temp_path =
                                    fetch_temp_audio_for_whisper(&api_clone, track_id, ram_hit)
                                        .await;
                                match temp_path {
                                    Ok(path) => {
                                        std::thread::spawn(move || {
                                            let work_path = if let Some((s_bin, s_mod)) = sep_cli {
                                                match separate_vocals_if_possible(
                                                    track_id, &s_bin, &s_mod, &path,
                                                ) {
                                                    Ok(voc) => {
                                                        let _ = std::fs::remove_file(&path);
                                                        voc
                                                    }
                                                    Err(err) => {
                                                        logger::log_error("vocal-sep", &err);
                                                        path
                                                    }
                                                }
                                            } else {
                                                path
                                            };
                                            if let Some((bin, model, tokens)) = chosen_gigaam {
                                                run_gigaam_worker(
                                                    track_id,
                                                    duration_sec,
                                                    bin,
                                                    model,
                                                    tokens,
                                                    align_plain,
                                                    work_path,
                                                    true,
                                                    cancel,
                                                    emit_clone,
                                                    save_tx,
                                                );
                                            } else if let Some((bin, model)) = chosen_whisper {
                                                run_whisper_worker(
                                                    track_id,
                                                    duration_sec,
                                                    bin,
                                                    model,
                                                    lang,
                                                    align_plain,
                                                    work_path,
                                                    true,
                                                    cancel,
                                                    emit_clone,
                                                    save_tx,
                                                );
                                            }
                                        });
                                    }
                                    Err(err) => {
                                        logger::log_error(
                                            "lyrics",
                                            &format!(
                                                "asr audio fetch failed for {track_id}: {err}"
                                            ),
                                        );
                                        emit_clone(BackendEvent::LyricsUpdated {
                                            track_id,
                                            status: LyricsStatus::NotFound,
                                        });
                                    }
                                }
                            });
                        }
                    }
                    BackendCmd::ResolveUrl { req_id, url } => {
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        rt.spawn(async move {
                            match api_clone.resolve_url(&url).await {
                                Ok(ApiResolved::Track(tr)) => {
                                    let mapped = map_api_track(0, &tr, false);
                                    emit_clone(BackendEvent::UrlResolved {
                                        req_id,
                                        item: UiResolved::Track(Box::new(mapped)),
                                    });
                                }
                                Ok(ApiResolved::User(u)) => {
                                    let mapped =
                                        map_api_artist(&u, Vec::new(), Vec::new(), Vec::new());
                                    emit_clone(BackendEvent::UrlResolved {
                                        req_id,
                                        item: UiResolved::Artist(Box::new(mapped)),
                                    });
                                }
                                Ok(ApiResolved::Playlist(pl)) => {
                                    let mut raw = pl.tracks;
                                    let needs_hydrate =
                                        !raw.is_empty() && raw.iter().any(|t| !t.is_playable());
                                    if needs_hydrate {
                                        let ids: Vec<u64> =
                                            raw.iter().take(40).map(|t| t.id).collect();
                                        if let Ok(full) = api_clone.tracks_by_ids(&ids).await {
                                            raw = reorder_tracks_by_ids(&ids, full);
                                        }
                                    }
                                    let tracks: Vec<UiTrack> = raw
                                        .iter()
                                        .filter(|t| t.is_playable())
                                        .enumerate()
                                        .map(|(i, t)| map_api_track(i, t, false))
                                        .collect();
                                    let first_track = tracks.first().cloned();
                                    let artwork_url = pl
                                        .artwork_url
                                        .as_deref()
                                        .or_else(|| {
                                            first_track
                                                .as_ref()
                                                .and_then(|t| t.artwork_url.as_deref())
                                        })
                                        .map(|u| upgrade_artwork_url(u, "t300x300"));
                                    let pid = pl.id.as_ref().and_then(|v| v.as_u64()).unwrap_or(0);
                                    let accent_hex = ART_FALLBACK_COLORS
                                        [(pid as usize) % ART_FALLBACK_COLORS.len()];
                                    emit_clone(BackendEvent::UrlResolved {
                                        req_id,
                                        item: UiResolved::Playlist(Box::new(UiMix {
                                            tag: "Плейлист".to_owned(),
                                            title: pl.title,
                                            subtitle: if pl.user.username.is_empty() {
                                                "Подборка SoundCloud".to_owned()
                                            } else {
                                                pl.user.username
                                            },
                                            owner_id: (pl.user.id > 0).then_some(pl.user.id),
                                            bg_hex: 0x132422,
                                            accent_hex,
                                            artwork_url,
                                            first_track,
                                            tracks,
                                        })),
                                    });
                                }
                                Err(err) => {
                                    logger::log_error(
                                        "resolve",
                                        &format!("resolve_url failed: {err}"),
                                    );
                                    emit_clone(BackendEvent::ResolveFailed {
                                        req_id,
                                        error: "Не удалось открыть ссылку SoundCloud".to_owned(),
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::CreatePlaylist {
                        title,
                        description,
                    } => {
                        // SoundCloud gates POST /playlists behind a DataDome CAPTCHA (HTTP 403),
                        // so user-created playlists persist cleanly in local SQLite instead.
                        let mut stored = db
                            .as_ref()
                            .and_then(|d| {
                                d.get_setting::<Vec<(u64, String, String, u32)>>(
                                    SETTING_LOCAL_PLAYLISTS,
                                )
                                .ok()
                                .flatten()
                            })
                            .unwrap_or_default();
                        let id = next_local_playlist_id(&stored);
                        let color_hex =
                            ART_FALLBACK_COLORS[(id as usize + title.len()) % ART_FALLBACK_COLORS.len()];
                        stored.insert(0, (id, title.clone(), description, color_hex));
                        let save_res = db
                            .as_ref()
                            .map(|d| d.set_setting(SETTING_LOCAL_PLAYLISTS, &stored));
                        match save_res {
                            Some(Err(err)) => {
                                logger::log_error(
                                    "playlist",
                                    &format!("save local playlist failed: {err}"),
                                );
                                emit(BackendEvent::PlaylistCreated {
                                    playlist: None,
                                    error: Some("Не удалось сохранить плейлист локально".to_owned()),
                                });
                            }
                            _ => {
                                logger::log_info(
                                    "playlist",
                                    &format!("saved local playlist id={id} title='{title}'"),
                                );
                                emit(BackendEvent::PlaylistCreated {
                                    playlist: Some(UiPlaylist {
                                        id: Some(id),
                                        title,
                                        track_count: 0,
                                        color_hex,
                                        artwork_url: None,
                                        tracks: Vec::new(),
                                    }),
                                    error: None,
                                });
                            }
                        }
                    }
                    BackendCmd::ToggleTrackInPlaylist {
                        playlist_id,
                        track,
                        add,
                    } => {
                        if let Some(ref d) = db {
                            let mut rec =
                                TrackRecord::new(TrackId(track.id), &track.title, &track.artist);
                            rec.artist_id = track.artist_id;
                            rec.duration_sec = track.duration_sec;
                            rec.artwork_url = track.artwork_url.clone();
                            rec.stream_url = track.transcoding_url.clone();
                            rec.waveform_url = track.waveform_url.clone();
                            rec.permalink_url = track.permalink_url.clone();
                            if let Err(err) = d.upsert_track(&rec) {
                                logger::log_error(
                                    "playlist",
                                    &format!("upsert_track failed for playlist: {err}"),
                                );
                            }

                            let mut links = d
                                .get_setting::<Vec<(u64, Vec<u64>)>>(SETTING_LOCAL_PLAYLIST_TRACKS)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            if let Some((_, ids)) =
                                links.iter_mut().find(|(pid, _)| *pid == playlist_id)
                            {
                                if add {
                                    if !ids.contains(&track.id) {
                                        ids.push(track.id);
                                    }
                                } else {
                                    ids.retain(|&tid| tid != track.id);
                                }
                            } else if add {
                                links.push((playlist_id, vec![track.id]));
                            }
                            if let Err(err) = d.set_setting(SETTING_LOCAL_PLAYLIST_TRACKS, &links) {
                                logger::log_error(
                                    "playlist",
                                    &format!("save local playlist tracks failed: {err}"),
                                );
                            } else {
                                logger::log_info(
                                    "playlist",
                                    &format!(
                                        "{} track={} playlist={playlist_id}",
                                        if add { "added" } else { "removed" },
                                        track.id
                                    ),
                                );
                            }
                            if let Some(updated) = load_local_playlists(Some(d))
                                .into_iter()
                                .find(|p| p.id == Some(playlist_id))
                            {
                                emit(BackendEvent::LocalPlaylistUpdated(updated));
                            }
                        }
                    }
                    BackendCmd::RefreshQueueFromSeed { track_id } => {
                        let api_clone = api.clone();
                        let emit_clone = emit.clone();
                        rt.spawn(async move {
                            if let Ok(raw) = api_clone.related_tracks(track_id, 20).await {
                                let tracks: Vec<UiTrack> = raw
                                    .iter()
                                    .filter(|t| t.is_playable() && t.id != track_id)
                                    .enumerate()
                                    .map(|(i, t)| map_api_track(i, t, false))
                                    .collect();
                                if !tracks.is_empty() {
                                    emit_clone(BackendEvent::QueueSeedRefreshed {
                                        seed_track_id: track_id,
                                        tracks,
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::LoadStorageStats => {
                        emit(BackendEvent::StorageStatsLoaded(collect_storage_stats(
                            disk_cache.as_deref(),
                        )));
                        emit(BackendEvent::OfflineListLoaded(load_offline_list(
                            db.as_ref(),
                        )));
                    }
                    BackendCmd::OpenExternalUrl(url) => {
                        if url.starts_with("https://") {
                            #[cfg(target_os = "windows")]
                            {
                                // rundll32 avoids cmd.exe splitting `&` in query strings or flashing a console.
                                let _ = std::process::Command::new("rundll32")
                                    .args(["url.dll,FileProtocolHandler", &url])
                                    .spawn();
                            }
                            #[cfg(not(target_os = "windows"))]
                            {
                                let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
                            }
                        }
                    }
                    BackendCmd::DeleteOfflineTrack(track_id) => {
                        if let Some(ref cache) = disk_cache {
                            let _ = cache.remove_offline(&format!("offline:{track_id}"));
                        }
                        if let Some(ref d) = db {
                            if let Ok(Some(rec)) = d.get_offline_download(TrackId(track_id))
                                && let Some(path) = rec.file_path
                            {
                                let _ = std::fs::remove_file(path);
                            }
                            let _ = d.delete_offline_download(TrackId(track_id));
                            emit(BackendEvent::OfflineListLoaded(load_offline_list(Some(d))));
                            emit(BackendEvent::OfflineTracksLoaded(load_offline_tracks(
                                Some(d),
                            )));
                        }
                        emit(BackendEvent::OfflineChanged {
                            track_id,
                            offline: false,
                        });
                        emit(BackendEvent::StorageStatsLoaded(collect_storage_stats(
                            disk_cache.as_deref(),
                        )));
                    }
                    BackendCmd::CopyToClipboard(text) => {
                        #[cfg(target_os = "windows")]
                        {
                            use std::io::Write;
                            use std::process::{Command, Stdio};
                            let mut cmd = Command::new("powershell");
                            hide_console(&mut cmd);
                            if let Ok(mut child) = cmd
                                .args(["-NoProfile", "-Command", "Set-Clipboard -Value ([Console]::In.ReadToEnd())"])
                                .stdin(Stdio::piped())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .spawn()
                            {
                                if let Some(mut stdin) = child.stdin.take() {
                                    let _ = stdin.write_all(text.as_bytes());
                                }
                                let _ = child.wait();
                            }
                        }
                        #[cfg(not(target_os = "windows"))]
                        let _ = text;
                    }
                    BackendCmd::SaveResumePositions(map) => {
                        if let Some(ref d) = db {
                            let _ = d.set_setting(SETTING_RESUME_POSITIONS, &map);
                        }
                    }
                    BackendCmd::ClearStorage { covers, offline } => {
                        if let Some(ref c) = disk_cache {
                            if covers {
                                let _ = c.clear_kind(CacheKind::Cover);
                                let _ = c.clear_kind(CacheKind::Audio);
                            }
                            if offline {
                                let _ = c.clear_offline();
                            }
                        }
                        emit(BackendEvent::StorageStatsLoaded(collect_storage_stats(
                            disk_cache.as_deref(),
                        )));
                    }
                    BackendCmd::SetCacheLimit { max_bytes } => {
                        if let Some(ref c) = disk_cache {
                            let _ = c.set_max_bytes(max_bytes);
                        }
                        emit(BackendEvent::StorageStatsLoaded(collect_storage_stats(
                            disk_cache.as_deref(),
                        )));
                    }
                }
            }
            while let Ok((tid, doc)) = lyrics_save_rx.try_recv() {
                persist_lyrics_doc(db.as_ref(), &dir, tid, &doc, None);
            }
        })
        .expect("spawn backend worker thread");

    BackendHandle {
        tx: cmd_tx,
        rx: evt_rx,
    }
}

fn load_user_library(
    rt: &tokio::runtime::Runtime,
    api: &SoundCloudClient,
    db: Option<&Database>,
    emit: &impl Fn(BackendEvent),
) {
    match rt.block_on(api.me_stream(20)) {
        Ok(feed) => {
            let tracks: Vec<ApiTrack> = feed
                .collection
                .into_iter()
                .filter_map(|e| e.track)
                .collect();
            logger::log_info(
                "feed",
                &format!("loaded {} tracks from /stream", tracks.len()),
            );
            if !tracks.is_empty() {
                emit(BackendEvent::FeedLoaded(map_and_cache_tracks(
                    db, None, &tracks,
                )));
            }
        }
        Err(err) => logger::log_error("feed", &format!("/stream failed: {err}")),
    }
    match rt.block_on(api.me()) {
        Ok(me) => {
            match rt.block_on(api.user_likes_tracks(me.id, 40)) {
                Ok(likes) => {
                    logger::log_info("library", &format!("loaded {} liked tracks", likes.len()));
                    let mapped: Vec<UiTrack> = likes
                        .iter()
                        .enumerate()
                        .map(|(i, t)| map_api_track(i, t, true))
                        .collect();
                    emit(BackendEvent::LikesLoaded(mapped));
                }
                Err(err) => logger::log_error("library", &format!("track_likes failed: {err}")),
            }
            match rt.block_on(api.user_playlists(me.id, 24)) {
                Ok(pls) => {
                    logger::log_info(
                        "library",
                        &format!("loaded {} playlists", pls.collection.len()),
                    );
                    let mut mapped = load_local_playlists(db);
                    mapped.extend(pls.collection.iter().map(map_api_playlist));
                    emit(BackendEvent::PlaylistsLoaded(mapped));
                }
                Err(err) => {
                    logger::log_error("library", &format!("playlists failed: {err}"));
                    let local_pls = load_local_playlists(db);
                    if !local_pls.is_empty() {
                        emit(BackendEvent::PlaylistsLoaded(local_pls));
                    }
                }
            }
        }
        Err(err) => logger::log_error("library", &format!("me() failed: {err}")),
    }
}

fn load_home_shelves(
    rt: &tokio::runtime::Runtime,
    api: &SoundCloudClient,
    db: Option<&Database>,
    disk_cache: Option<&DiskCache>,
    emit: &impl Fn(BackendEvent),
) {
    let recent = rt
        .block_on(api.me_play_history(12))
        .map(|tracks| map_and_cache_tracks(db, disk_cache, &tracks))
        .unwrap_or_default();

    let mut mixes = Vec::new();
    let mut related = Vec::new();
    let palette_pairs = [
        (0x2A140A, 0xFF5500),
        (0x102422, 0x2D8A7E),
        (0x241C12, 0xC78A3E),
        (0x1C1526, 0x7A68C8),
        (0x221619, 0xB85A6D),
    ];

    match rt.block_on(api.mixed_selections(8)) {
        Ok(page) => {
            for (s_idx, sel) in page.collection.iter().enumerate() {
                for item in &sel.items.collection {
                    let mut tracks = item.tracks.clone();
                    let mut hydrated_art = item
                        .artwork_url
                        .clone()
                        .or_else(|| item.calculated_artwork_url.clone());

                    // Hydrate empty playlist/system-playlist stubs so mixes have real covers & playable tracks!
                    if tracks.is_empty() && mixes.len() < 10 {
                        let urn = item
                            .urn
                            .as_deref()
                            .or_else(|| item.id.as_ref().and_then(|v| v.as_str()));
                        if let Some(u) = urn
                            && u.starts_with("soundcloud:system-playlists:")
                            && let Ok(full) = rt.block_on(api.system_playlist(u))
                        {
                            tracks = full.tracks;
                            if hydrated_art.is_none() {
                                hydrated_art = full.artwork_url.or(full.calculated_artwork_url);
                            }
                        } else if let Some(pid) = item.id.as_ref().and_then(|v| v.as_u64())
                            && let Ok(full) = rt.block_on(api.playlist(pid))
                        {
                            tracks = full.tracks;
                            if hydrated_art.is_none() {
                                hydrated_art = full.artwork_url.or(full.calculated_artwork_url);
                            }
                        }
                    }

                    // Batch-hydrate stub tracks (`{id, kind, policy}` with no `media`) preserving original mix order!
                    let needs_hydration = !tracks.is_empty()
                        && tracks
                            .iter()
                            .any(|t| !t.is_playable() && t.title.is_empty());
                    if needs_hydration && mixes.len() < 10 {
                        let ids: Vec<u64> = tracks.iter().take(30).map(|t| t.id).collect();
                        if let Ok(full_tracks) = rt.block_on(api.tracks_by_ids(&ids)) {
                            tracks = reorder_tracks_by_ids(&ids, full_tracks);
                        }
                    }

                    let hydrated_ui: Vec<UiTrack> = tracks
                        .iter()
                        .filter(|t| t.is_playable())
                        .enumerate()
                        .map(|(idx, t)| map_api_track(idx, t, false))
                        .collect();
                    let first_track = hydrated_ui.first().cloned();
                    let art = hydrated_art
                        .as_deref()
                        .or_else(|| first_track.as_ref().and_then(|t| t.artwork_url.as_deref()))
                        .map(|u| upgrade_artwork_url(u, "t300x300"));
                    if mixes.len() < 10
                        && let Some(ref title) = item.title
                    {
                        let (bg_hex, accent_hex) = palette_pairs[mixes.len() % palette_pairs.len()];
                        mixes.push(UiMix {
                            tag: translate_shelf_tag(&sel.title),
                            title: title.clone(),
                            subtitle: item
                                .description
                                .as_deref()
                                .filter(|d| !d.is_empty())
                                .unwrap_or("Подборка SoundCloud")
                                .to_owned(),
                            owner_id: None,
                            bg_hex,
                            accent_hex,
                            artwork_url: art,
                            first_track: first_track.clone(),
                            tracks: hydrated_ui.clone(),
                        });
                    }
                    if (s_idx >= 1 || related.len() < 8) && related.len() < 16 {
                        for t in hydrated_ui.iter().take(6) {
                            if related.len() < 16 && !related.iter().any(|r: &UiTrack| r.id == t.id)
                            {
                                related.push(t.clone());
                            }
                        }
                    }
                }
            }
            logger::log_info(
                "home",
                &format!(
                    "loaded {} recent, {} mixes, {} related",
                    recent.len(),
                    mixes.len(),
                    related.len()
                ),
            );
        }
        Err(err) => {
            logger::log_error("mixed_selections", &err.to_string());
        }
    }

    if !recent.is_empty() || !mixes.is_empty() || !related.is_empty() {
        emit(BackendEvent::HomeShelvesLoaded {
            recent,
            mixes,
            related,
        });
    }
}

/// Preserves the exact playlist/mix track order after SoundCloud's unordered `GET /tracks?ids=...`.
pub fn reorder_tracks_by_ids(ids: &[u64], fetched: Vec<ApiTrack>) -> Vec<ApiTrack> {
    let mut by_id: std::collections::HashMap<u64, ApiTrack> =
        fetched.into_iter().map(|t| (t.id, t)).collect();
    ids.iter().filter_map(|id| by_id.remove(id)).collect()
}

fn map_and_cache_tracks(
    db: Option<&Database>,
    disk_cache: Option<&DiskCache>,
    api_tracks: &[ApiTrack],
) -> Vec<UiTrack> {
    api_tracks
        .iter()
        .filter(|t| t.is_playable())
        .enumerate()
        .map(|(i, t)| {
            let liked = db
                .and_then(|d| d.is_liked(TrackId(t.id)).ok())
                .unwrap_or(false);
            let offline = disk_cache
                .and_then(|c| c.contains_offline(&format!("offline:{}", t.id)).ok())
                .unwrap_or(false);
            if let Some(d) = db {
                let mut rec = TrackRecord::new(TrackId(t.id), &t.title, &t.user.username);
                rec.duration_sec = (t.duration / 1000) as u32;
                rec.waveform_url = t.waveform_url.clone();
                rec.permalink_url = t.permalink_url.clone();
                let _ = d.upsert_track(&rec);
            }
            let mut mapped = map_api_track(i, t, liked);
            mapped.offline = offline;
            mapped
        })
        .collect()
}

fn encode_waveform(w: WaveformStyle) -> &'static str {
    match w {
        WaveformStyle::Pulse => "pulse",
        WaveformStyle::Fft => "fft",
        WaveformStyle::Line => "line",
    }
}

fn decode_waveform(s: &str) -> WaveformStyle {
    match s {
        "fft" => WaveformStyle::Fft,
        "line" => WaveformStyle::Line,
        _ => WaveformStyle::Pulse,
    }
}

fn encode_codec(c: StreamCodec) -> &'static str {
    match c {
        StreamCodec::Opus => "opus",
        StreamCodec::Mp3 => "mp3",
    }
}

fn decode_codec(s: &str) -> StreamCodec {
    if s == "mp3" {
        StreamCodec::Mp3
    } else {
        StreamCodec::Opus
    }
}

fn encode_eq(p: EqPreset) -> &'static str {
    match p {
        EqPreset::Flat => "flat",
        EqPreset::Bass => "bass",
        EqPreset::Vocal => "vocal",
        EqPreset::Electronic => "electronic",
        EqPreset::Club => "club",
        EqPreset::LateNight => "late_night",
        EqPreset::Custom => "custom",
    }
}

fn decode_eq(s: &str) -> EqPreset {
    match s {
        "bass" => EqPreset::Bass,
        "vocal" => EqPreset::Vocal,
        "electronic" => EqPreset::Electronic,
        "club" => EqPreset::Club,
        "late_night" => EqPreset::LateNight,
        "custom" => EqPreset::Custom,
        _ => EqPreset::Flat,
    }
}

pub fn demo_storage_stats() -> StorageStats {
    StorageStats {
        covers_bytes: 186 * 1024 * 1024,
        offline_bytes: 218 * 1024 * 1024,
        db_bytes: 8 * 1024 * 1024,
        max_bytes: 2 * 1024 * 1024 * 1024,
    }
}

fn next_local_playlist_id(existing: &[(u64, String, String, u32)]) -> u64 {
    existing
        .iter()
        .map(|(id, _, _, _)| *id)
        .max()
        .map(|m| m.max(LOCAL_PLAYLIST_ID_BASE) + 1)
        .unwrap_or(LOCAL_PLAYLIST_ID_BASE)
}

fn load_local_playlists(db: Option<&Database>) -> Vec<UiPlaylist> {
    let Some(db) = db else {
        return Vec::new();
    };
    let links: Vec<(u64, Vec<u64>)> = db
        .get_setting::<Vec<(u64, Vec<u64>)>>(SETTING_LOCAL_PLAYLIST_TRACKS)
        .ok()
        .flatten()
        .unwrap_or_default();
    db.get_setting::<Vec<(u64, String, String, u32)>>(SETTING_LOCAL_PLAYLISTS)
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|(id, title, _desc, color_hex)| {
            let track_ids = links
                .iter()
                .find(|(pid, _)| *pid == id)
                .map(|(_, ids)| ids.as_slice())
                .unwrap_or(&[]);
            let tracks: Vec<UiTrack> = track_ids
                .iter()
                .enumerate()
                .filter_map(|(i, &tid)| {
                    let rec = db.get_track(TrackId(tid)).ok().flatten()?;
                    let is_hls = rec.stream_url.as_deref().is_some_and(|u| {
                        u.contains("/hls") || u.contains(".m3u8") || u.contains("playlist")
                    });
                    let ext = rec
                        .stream_url
                        .as_deref()
                        .map(|u| {
                            if u.contains("mpeg") || u.contains("mp3") {
                                "mp3"
                            } else if u.contains("ogg") || u.contains("opus") {
                                "ogg"
                            } else {
                                "mp4"
                            }
                        })
                        .unwrap_or("mp4")
                        .to_owned();
                    let liked = db.is_liked(TrackId(tid)).unwrap_or(false);
                    Some(UiTrack {
                        id: rec.id.0,
                        rank: format!("{:02}", i + 1),
                        title: rec.title,
                        artist: rec.artist,
                        artist_id: rec.artist_id,
                        genre: Genre::All,
                        duration_sec: rec.duration_sec,
                        plays: if rec.play_count > 0 {
                            format_compact(rec.play_count)
                        } else {
                            String::new()
                        },
                        likes: if rec.like_count > 0 {
                            format_compact(rec.like_count)
                        } else {
                            String::new()
                        },
                        art_hex: ART_FALLBACK_COLORS[i % ART_FALLBACK_COLORS.len()],
                        liked,
                        offline: false,
                        snipped: false,
                        is_hls,
                        transcoding_url: rec.stream_url,
                        transcoding_ext: Some(ext),
                        artwork_url: rec.artwork_url,
                        waveform_url: rec.waveform_url,
                        permalink_url: rec.permalink_url,
                    })
                })
                .collect();
            let artwork_url = tracks.first().and_then(|t| t.artwork_url.clone());
            UiPlaylist {
                id: Some(id),
                title,
                track_count: tracks.len() as u32,
                color_hex,
                artwork_url,
                tracks,
            }
        })
        .collect()
}

fn collect_storage_stats(disk_cache: Option<&DiskCache>) -> StorageStats {
    let Some(c) = disk_cache else {
        return StorageStats {
            max_bytes: DEFAULT_CACHE_LIMIT_BYTES,
            ..Default::default()
        };
    };
    let covers = c
        .bytes_for_kind(CacheKind::Cover)
        .unwrap_or(0)
        .saturating_add(c.bytes_for_kind(CacheKind::Audio).unwrap_or(0));
    let offline = c.offline_total_bytes().unwrap_or(0);
    let max_bytes = c.max_bytes().unwrap_or(DEFAULT_CACHE_LIMIT_BYTES);
    let db_path = c.root().join("rustcloud.sqlite");
    let db_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    StorageStats {
        covers_bytes: covers,
        offline_bytes: offline,
        db_bytes,
        max_bytes,
    }
}

fn load_tracks_by_ids(db: Option<&Database>, ids: Vec<u64>, default_liked: bool) -> Vec<UiTrack> {
    let Some(db) = db else {
        return Vec::new();
    };
    ids.into_iter()
        .enumerate()
        .filter_map(|(i, tid)| {
            let rec = db.get_track(TrackId(tid)).ok().flatten()?;
            let is_hls = rec.stream_url.as_deref().is_some_and(|u| {
                u.contains("/hls") || u.contains(".m3u8") || u.contains("playlist")
            });
            let ext = rec
                .stream_url
                .as_deref()
                .map(|u| {
                    if u.contains("mpeg") || u.contains("mp3") {
                        "mp3"
                    } else if u.contains("ogg") || u.contains("opus") {
                        "ogg"
                    } else {
                        "mp4"
                    }
                })
                .unwrap_or("mp4")
                .to_owned();
            Some(UiTrack {
                id: rec.id.0,
                rank: format!("{:02}", i + 1),
                title: rec.title,
                artist: rec.artist,
                artist_id: rec.artist_id,
                genre: Genre::All,
                duration_sec: rec.duration_sec,
                plays: if rec.play_count > 0 {
                    format_compact(rec.play_count)
                } else {
                    String::new()
                },
                likes: if rec.like_count > 0 {
                    format_compact(rec.like_count)
                } else {
                    String::new()
                },
                art_hex: ART_FALLBACK_COLORS[i % ART_FALLBACK_COLORS.len()],
                liked: default_liked,
                offline: false,
                snipped: false,
                is_hls,
                transcoding_url: rec.stream_url,
                transcoding_ext: Some(ext),
                artwork_url: rec.artwork_url,
                waveform_url: rec.waveform_url,
                permalink_url: rec.permalink_url,
            })
        })
        .collect()
}

fn save_local_like_id(db: &Database, track_id: u64, liked: bool) {
    let mut local_ids = db
        .get_setting::<Vec<u64>>(SETTING_LOCAL_LIKED_IDS)
        .ok()
        .flatten()
        .unwrap_or_default();
    if liked {
        if !local_ids.contains(&track_id) {
            local_ids.insert(0, track_id);
        }
    } else {
        local_ids.retain(|&id| id != track_id);
    }
    let _ = db.set_setting(SETTING_LOCAL_LIKED_IDS, &local_ids);
}

fn load_local_likes(db: Option<&Database>) -> Vec<UiTrack> {
    let Some(db) = db else {
        return Vec::new();
    };
    let ids: Vec<u64> = db
        .get_setting::<Vec<u64>>(SETTING_LOCAL_LIKED_IDS)
        .ok()
        .flatten()
        .unwrap_or_default();
    load_tracks_by_ids(Some(db), ids, true)
}

fn lrc_filename(artist: &str, title: &str) -> String {
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| match c {
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                _ => c,
            })
            .collect::<String>()
            .trim()
            .to_owned()
    };
    format!("{} - {}.lrc", safe(artist), safe(title))
}

fn pick_lrc_dialog(
    save: bool,
    init_dir: &std::path::Path,
    default_name: Option<&str>,
) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let script = if save {
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
             $f = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true; ShowInTaskbar = $false; Size = New-Object System.Drawing.Size(0,0); StartPosition = 'CenterScreen' }; \
             $d = New-Object System.Windows.Forms.SaveFileDialog; \
             $d.Filter = 'LRC files (*.lrc)|*.lrc|Text files (*.txt)|*.txt|All files (*.*)|*.*'; \
             $d.DefaultExt = 'lrc'; \
             $d.AddExtension = $true; \
             $d.InitialDirectory = $env:RC_INIT_DIR; \
             $d.FileName = $env:RC_FILE_NAME; \
             if ($d.ShowDialog($f) -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.FileName }; \
             $f.Dispose()"
        } else {
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
             $f = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true; ShowInTaskbar = $false; Size = New-Object System.Drawing.Size(0,0); StartPosition = 'CenterScreen' }; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Filter = 'LRC files (*.lrc)|*.lrc|Text files (*.txt)|*.txt|All files (*.*)|*.*'; \
             $d.InitialDirectory = $env:RC_INIT_DIR; \
             if ($d.ShowDialog($f) -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.FileName }; \
             $f.Dispose()"
        };
        let mut cmd = std::process::Command::new("powershell");
        cmd.args(["-NoProfile", "-STA", "-Command", script])
            .env("RC_INIT_DIR", init_dir);
        if let Some(name) = default_name {
            cmd.env("RC_FILE_NAME", name);
        }
        hide_console(&mut cmd);
        let out = cmd.output().ok()?;
        let selected = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if selected.is_empty() {
            None
        } else {
            Some(PathBuf::from(selected))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (save, init_dir, default_name);
        None
    }
}

fn write_lrc_file(
    dir: &std::path::Path,
    artist: &str,
    title: &str,
    raw_lrc: &str,
) -> std::io::Result<PathBuf> {
    let out_dir = dir.join("lyrics");
    std::fs::create_dir_all(&out_dir)?;
    let path = out_dir.join(lrc_filename(artist, title));
    let tmp = path.with_extension("lrc.tmp");
    std::fs::write(&tmp, raw_lrc.as_bytes())?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

fn persist_lyrics_doc(
    db: Option<&Database>,
    dir: &std::path::Path,
    track_id: u64,
    doc: &LyricsDoc,
    disk_lrc: Option<(&str, &str)>,
) {
    let raw = if doc.synced {
        rustcloud_core::format_lrc_lines(&doc.lines, true)
    } else {
        doc.raw_lrc.clone()
    };
    if let Some(d) = db
        && let Err(err) = d.put_lyrics(TrackId(track_id), &doc.source, doc.synced, &raw)
    {
        logger::log_error(
            "lyrics",
            &format!("sqlite save failed for {track_id}: {err}"),
        );
    }
    if let Some((artist, title)) = disk_lrc {
        match write_lrc_file(dir, artist, title, &raw) {
            Ok(path) => logger::log_info(
                "lyrics",
                &format!("auto-saved lyrics for {track_id} to {}", path.display()),
            ),
            Err(err) => {
                logger::log_error("lyrics", &format!("disk save failed for {track_id}: {err}"))
            }
        }
    }
}

fn load_offline_list(db: Option<&Database>) -> Vec<(u64, String, String, u64)> {
    let Some(db) = db else {
        return Vec::new();
    };
    db.list_offline_downloads()
        .unwrap_or_default()
        .into_iter()
        .map(|rec| {
            let (title, artist) = db
                .get_track(rec.track_id)
                .ok()
                .flatten()
                .map(|t| (t.title, t.artist))
                .unwrap_or_else(|| (format!("Track {}", rec.track_id.0), String::new()));
            let size = rec.bytes_done.max(rec.bytes_total);
            (rec.track_id.0, title, artist, size)
        })
        .collect()
}

fn load_offline_tracks(db: Option<&Database>) -> Vec<UiTrack> {
    let Some(db) = db else {
        return Vec::new();
    };
    let ids: Vec<u64> = db
        .list_offline_downloads()
        .unwrap_or_default()
        .into_iter()
        .map(|rec| rec.track_id.0)
        .collect();
    let mut tracks = load_tracks_by_ids(Some(db), ids, false);
    for t in &mut tracks {
        t.offline = true;
    }
    tracks
}

fn load_history(db: Option<&Database>) -> Vec<UiTrack> {
    let Some(db) = db else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<u64> = db
        .history(120)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| seen.insert(e.track_id.0).then_some(e.track_id.0))
        .take(50)
        .collect();
    load_tracks_by_ids(Some(db), ids, false)
}

/// Picks the best Windows x64 CPU `whisper-bin-x64.zip` URL from GitHub Releases JSON.
/// Handles both `/releases?per_page=N` (newest-first array, skipping assetless tags like `v1.9.6`)
/// and single-release objects.
fn pick_whisper_windows_x64_url(meta: &serde_json::Value) -> Option<String> {
    let pick_from_release = |rel: &serde_json::Value| -> Option<String> {
        let arr = rel.get("assets")?.as_array()?;
        let mut fallback: Option<String> = None;
        for item in arr {
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(url) = item.get("browser_download_url").and_then(|v| v.as_str()) else {
                continue;
            };
            if name == "whisper-bin-x64.zip" {
                return Some(url.to_owned());
            }
            let lower = name.to_ascii_lowercase();
            if fallback.is_none()
                && lower.contains("bin-x64")
                && lower.ends_with(".zip")
                && !lower.contains("cuda")
                && !lower.contains("cublas")
                && !lower.contains("arm64")
            {
                fallback = Some(url.to_owned());
            }
        }
        fallback
    };
    if let Some(releases) = meta.as_array() {
        return releases.iter().find_map(pick_from_release);
    }
    pick_from_release(meta)
}

async fn download_whisper_bundle(
    api: &SoundCloudClient,
    models_dir: &std::path::Path,
    model: WhisperModel,
    emit: &(impl Fn(BackendEvent) + Send + Sync),
) -> Result<(), String> {
    std::fs::create_dir_all(models_dir).map_err(|e| format!("mkdir models: {e}"))?;

    // 1. Stream selected GGML model directly to disk with long timeout & real % progress.
    let model_path = models_dir.join(model.filename());
    if !model_path.is_file() {
        rustcloud_api::download_file_streaming(model.url(), &model_path, |frac| {
            emit(BackendEvent::WhisperStatus {
                installed: false,
                downloading: true,
                progress: (frac * 0.68).clamp(0.02, 0.68),
                note: Some(format!("Загрузка {}...", model.filename())),
            });
        })
        .await?;
    }

    emit(BackendEvent::WhisperStatus {
        installed: find_whisper_cli(models_dir).is_some(),
        downloading: true,
        progress: 0.70,
        note: Some("Загрузка whisper-cli.exe...".to_owned()),
    });

    // 2. Download official Windows x64 whisper-cli archive from GitHub Releases if absent.
    if find_whisper_cli(models_dir).is_none() {
        let meta_bytes = api
            .fetch_bytes(WHISPER_RELEASE_API)
            .await
            .map_err(|e| format!("github release query failed: {e}"))?;
        let meta: serde_json::Value =
            serde_json::from_slice(&meta_bytes).map_err(|e| format!("release json: {e}"))?;
        let zip_url = pick_whisper_windows_x64_url(&meta)
            .ok_or_else(|| "Windows x64 archive not found in recent releases".to_owned())?;
        let zip_path = models_dir.join("whisper-bin-x64.zip");
        rustcloud_api::download_file_streaming(&zip_url, &zip_path, |frac| {
            emit(BackendEvent::WhisperStatus {
                installed: false,
                downloading: true,
                progress: (0.70 + frac * 0.25).clamp(0.70, 0.95),
                note: Some("Загрузка whisper-cli.exe...".to_owned()),
            });
        })
        .await?;
        let mut ps = std::process::Command::new("powershell");
        hide_console(&mut ps);
        let status = ps
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
                    zip_path.display(),
                    models_dir.display()
                ),
            ])
            .status()
            .map_err(|e| format!("expand archive failed: {e}"))?;
        let _ = std::fs::remove_file(&zip_path);
        if !status.success() {
            return Err("Не удалось распаковать whisper.cpp".to_owned());
        }
        // Promote whisper-cli.exe out of Release/ subfolder if archive nested it.
        for sub in ["Release/whisper-cli.exe", "whisper-cli.exe"] {
            let candidate = models_dir.join(sub);
            let dst = models_dir.join("whisper-cli.exe");
            if candidate.is_file() && candidate != dst {
                let _ = std::fs::copy(&candidate, &dst);
                break;
            }
        }
    }
    Ok(())
}

fn find_whisper_cli(models_dir: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    // Prefer higher-accuracy models (especially for Russian singing/rap).
    let model = [
        "ggml-large-v3-turbo-q5_0.bin",
        "ggml-large-v3-turbo.bin",
        "ggml-medium.bin",
        "ggml-small.bin",
        "ggml-base.bin",
        "ggml-tiny.bin",
    ]
    .iter()
    .map(|name| models_dir.join(name))
    .find(|p| p.is_file())?;
    // Prefer Release/whisper-cli.exe so Windows loads whisper.dll, ggml*.dll, and SDL2.dll beside it.
    let candidates = [
        models_dir.join("Release").join("whisper-cli.exe"),
        models_dir.join("whisper-cli.exe"),
        models_dir.join("whisper.exe"),
        PathBuf::from("whisper-cli.exe"),
        PathBuf::from("whisper-cli"),
        PathBuf::from("whisper"),
    ];
    let bin = candidates.into_iter().find(|p| {
        if p.components().count() > 1 {
            p.is_file()
        } else {
            let mut probe = std::process::Command::new(p);
            hide_console(&mut probe);
            probe
                .arg("--help")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok()
        }
    })?;
    Some((bin, model))
}

fn write_wav_16k_mono(
    path: &std::path::Path,
    samples: &[f32],
    src_rate: u32,
) -> Result<(), String> {
    let rate = src_rate.max(1) as f32;
    // Vocal-conditioning DSP before Whisper:
    // 1. Mid/side emphasis (dampens panned synths/reverb while preserving centered vocals).
    // 2. 2-stage cascaded 1-pole HPF ~110 Hz (12 dB/oct cuts 808/sub-bass overload).
    // 3. 1-pole LPF ~7 kHz (cuts cymbal fizz & aliasing above 16 kHz Nyquist).
    // 4. Envelope compressor (evens out loud drums vs quiet/fast vocals before normalization).
    let hp_rc = 1.0 / (2.0 * std::f32::consts::PI * 110.0);
    let dt = 1.0 / rate;
    let hp_alpha = hp_rc / (hp_rc + dt);
    let lp_rc = 1.0 / (2.0 * std::f32::consts::PI * 7_000.0);
    let lp_alpha = dt / (lp_rc + dt);
    let atk = (-dt / 0.005).exp();
    let rel = (-dt / 0.120).exp();
    let threshold = 0.16_f32;
    let slope = 1.0 - 1.0 / 3.0; // 3:1 soft compression ratio

    let mut mono = Vec::with_capacity(samples.len() / 2);
    let mut hp1_in = 0.0_f32;
    let mut hp1_out = 0.0_f32;
    let mut hp2_in = 0.0_f32;
    let mut hp2_out = 0.0_f32;
    let mut lp_prev = 0.0_f32;
    let mut env = 0.0_f32;
    let mut peak = 0.0_f32;
    for &[l, r] in samples.as_chunks::<2>().0 {
        let mid = 0.5 * (l + r);
        let side = 0.5 * (l - r);
        let side_ratio = side.abs() / (mid.abs() + side.abs() + 0.001);
        let vocal_mix = mid * (1.0 - 0.38 * side_ratio);
        let hp1 = hp_alpha * (hp1_out + vocal_mix - hp1_in);
        hp1_in = vocal_mix;
        hp1_out = hp1;
        let hp2 = hp_alpha * (hp2_out + hp1 - hp2_in);
        hp2_in = hp1;
        hp2_out = hp2;
        lp_prev += lp_alpha * (hp2 - lp_prev);
        let abs_v = lp_prev.abs();
        env = if abs_v > env {
            atk * env + (1.0 - atk) * abs_v
        } else {
            rel * env + (1.0 - rel) * abs_v
        };
        let gain = if env > threshold {
            (threshold / env).powf(slope)
        } else {
            1.0
        };
        let comp = lp_prev * gain;
        peak = peak.max(comp.abs());
        mono.push(comp);
    }

    // Normalize softly to -1.5 dBFS (0.84) so loud clipped masters and quiet verses decode evenly.
    let norm = if peak > 1e-4 {
        (0.84 / peak).min(6.0)
    } else {
        1.0
    };
    for s in &mut mono {
        *s = (*s * norm).clamp(-1.0, 1.0);
    }

    let dst_rate = 16_000_u32;
    let out_len = ((mono.len() as f64) * (dst_rate as f64) / (rate as f64)).round() as usize;
    let mut pcm16 = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) * (rate as f64) / (dst_rate as f64);
        let lo = (src_pos.floor() as usize).min(mono.len().saturating_sub(1));
        let hi = (lo + 1).min(mono.len().saturating_sub(1));
        let frac = (src_pos - lo as f64) as f32;
        let v = mono.get(lo).copied().unwrap_or(0.0) * (1.0 - frac)
            + mono.get(hi).copied().unwrap_or(0.0) * frac;
        pcm16.push((v.clamp(-1.0, 1.0) * 32767.0).round() as i16);
    }
    let data_bytes = (pcm16.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&dst_rate.to_le_bytes());
    buf.extend_from_slice(&(dst_rate * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for s in pcm16 {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, buf).map_err(|e| format!("write temp wav: {e}"))
}

async fn fetch_temp_audio_for_whisper(
    api: &SoundCloudClient,
    track_id: u64,
    ram_hit: Option<(String, Vec<u8>)>,
) -> Result<PathBuf, String> {
    let (ext, bytes) = if let Some(hit) = ram_hit {
        hit
    } else {
        let tr = api
            .track(track_id)
            .await
            .map_err(|e| format!("fetch track: {e}"))?;
        let tc = tr
            .media
            .transcodings
            .iter()
            .find(|t| t.format.protocol == "progressive" && t.format.mime_type.contains("mpeg"))
            .or_else(|| tr.preferred_transcoding(false))
            .ok_or_else(|| "no playable transcoding".to_owned())?;
        let ext = if tc.format.mime_type.contains("mpeg") || tc.preset.contains("mp3") {
            "mp3"
        } else if tc.format.mime_type.contains("ogg") || tc.preset.contains("opus") {
            "ogg"
        } else {
            "mp4"
        };
        let stream = api
            .resolve_stream_url(&tc.url)
            .await
            .map_err(|e| format!("resolve stream: {e}"))?;
        if tc.format.protocol == "hls" || stream.url.contains(".m3u8") {
            let (init_url, segs) = api
                .fetch_hls_manifest(&stream.url)
                .await
                .map_err(|e| format!("hls manifest: {e}"))?;
            let mut all = Vec::new();
            if let Some(u) = init_url {
                all.extend_from_slice(
                    &api.fetch_bytes(&u)
                        .await
                        .map_err(|e| format!("hls init: {e}"))?,
                );
            }
            for u in segs.into_iter().take(180) {
                if all.len() >= 48 * 1024 * 1024 {
                    break;
                }
                all.extend_from_slice(
                    &api.fetch_bytes(&u)
                        .await
                        .map_err(|e| format!("hls seg: {e}"))?,
                );
            }
            (ext.to_owned(), all)
        } else {
            let data = api
                .fetch_bytes(&stream.url)
                .await
                .map_err(|e| format!("download audio: {e}"))?;
            (ext.to_owned(), data)
        }
    };
    let tmp_dir = std::env::temp_dir();
    // Always preprocess through our vocal-conditioning DSP chain into 16 kHz mono WAV when possible.
    if let Ok((pcm, rate)) = rustcloud_audio::decode_to_pcm(bytes.clone(), Some(&ext)) {
        let out = tmp_dir.join(format!("rustcloud-whisper-{track_id}.wav"));
        write_wav_16k_mono(&out, &pcm, rate)?;
        Ok(out)
    } else if matches!(ext.as_str(), "mp3" | "ogg" | "flac" | "wav") {
        let out = tmp_dir.join(format!("rustcloud-whisper-{track_id}.{ext}"));
        std::fs::write(&out, bytes).map_err(|e| format!("write temp audio: {e}"))?;
        Ok(out)
    } else {
        Err("decode audio for whisper failed".to_owned())
    }
}

#[allow(clippy::too_many_arguments)]
fn run_whisper_worker(
    track_id: u64,
    duration_sec: u32,
    bin: PathBuf,
    model: PathBuf,
    lang: String,
    align_plain: Option<LyricsDoc>,
    audio_path: PathBuf,
    delete_after: bool,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    emit: impl Fn(BackendEvent) + Send + Sync + 'static,
    save_tx: mpsc::Sender<(u64, LyricsDoc)>,
) {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    struct TempGuard(Option<PathBuf>);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let _guard = TempGuard(delete_after.then(|| audio_path.clone()));

    let mut cmd = Command::new(&bin);
    hide_console(&mut cmd);
    if let Some(parent) = bin.parent().filter(|p| !p.as_os_str().is_empty()) {
        cmd.current_dir(parent);
    }
    let mut child = match cmd
        .arg("-m")
        .arg(&model)
        .arg("-f")
        .arg(&audio_path)
        .arg("-l")
        .arg(&lang)
        // Reduce whisper music hallucinations and improve accuracy on fast vocals.
        .arg("-mc")
        .arg("0")
        .arg("-et")
        .arg("2.8")
        .arg("-bs")
        .arg("5")
        .arg("-bo")
        .arg("5")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            logger::log_error("lyrics", &format!("whisper spawn failed: {err}"));
            emit(BackendEvent::LyricsUpdated {
                track_id,
                status: LyricsStatus::NotFound,
            });
            return;
        }
    };

    let total_ms = duration_sec.saturating_mul(1000).max(1);
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut last_norm = String::new();
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut raw = Vec::new();
        // Read raw bytes + lossy UTF-8 so a single non-UTF-8 Cyrillic byte never truncates stdout.
        while reader.read_until(b'\n', &mut raw).unwrap_or(0) > 0 {
            let line = String::from_utf8_lossy(&raw).into_owned();
            raw.clear();
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                emit(BackendEvent::LyricsUpdated {
                    track_id,
                    status: LyricsStatus::NotFound,
                });
                return;
            }
            if let Some(seg) = parse_whisper_line(&line) {
                let low = seg.text.trim().to_lowercase();
                let is_junk = low.is_empty()
                    || low.contains("музыка")
                    || low.contains("music")
                    || low.contains("аплодисменты")
                    || low.contains("applause")
                    || low.contains("субтитры")
                    || low.contains("смех")
                    || low.chars().all(|c| !c.is_alphanumeric());
                if is_junk || low == last_norm {
                    continue;
                }
                last_norm = low;
                let progress = (seg.end_ms as f32 / total_ms as f32).clamp(0.05, 0.98);
                lines.push(seg);
                emit(BackendEvent::LyricsUpdated {
                    track_id,
                    status: LyricsStatus::Transcribing {
                        progress,
                        lines: lines.clone(),
                    },
                });
            }
        }
    }
    let stderr_handle = child.stderr.take().map(|err| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut BufReader::new(err), &mut s);
            s
        })
    });
    let status = child.wait().ok();
    let stderr_tail = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if lines.is_empty() {
        let tail: String = stderr_tail
            .lines()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        logger::log_error(
            "lyrics",
            &format!(
                "whisper produced 0 lines for track {track_id} (status={status:?}, file={}): {tail}",
                audio_path.display()
            ),
        );
        emit(BackendEvent::LyricsUpdated {
            track_id,
            status: LyricsStatus::NotFound,
        });
        return;
    }
    let doc = if let Some(plain) = align_plain {
        rustcloud_core::align_plain_to_whisper(&plain, &lines, total_ms)
    } else {
        let raw_lrc = LyricsDoc::lines_to_lrc(&lines);
        LyricsDoc {
            source: "whisper".to_owned(),
            synced: true,
            raw_lrc,
            lines,
        }
    };
    let _ = save_tx.send((track_id, doc.clone()));
    emit(BackendEvent::LyricsUpdated {
        track_id,
        status: LyricsStatus::Ready(doc),
    });
}

fn pick_sherpa_windows_x64_url(meta: &serde_json::Value) -> Option<String> {
    let pick_from_release = |rel: &serde_json::Value| -> Option<String> {
        let assets = rel.get("assets")?.as_array()?;
        let ok = |name: &str| {
            let low = name.to_ascii_lowercase();
            low.contains("win-x64")
                && low.contains("shared")
                && low.ends_with(".tar.bz2")
                && !low.contains("lib.tar")
                && !low.contains("debug")
        };
        assets
            .iter()
            .find(|a| {
                a.get("name").and_then(|v| v.as_str()).is_some_and(|n| {
                    let low = n.to_ascii_lowercase();
                    ok(n) && low.contains("minsizerel-no-tts")
                })
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.get("name").and_then(|v| v.as_str()).is_some_and(ok))
            })
            .and_then(|a| a.get("browser_download_url"))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    if let Some(list) = meta.as_array() {
        for rel in list {
            if let Some(url) = pick_from_release(rel) {
                return Some(url);
            }
        }
        return None;
    }
    pick_from_release(meta)
}

fn find_exe_recursive(dir: &std::path::Path, target: &str, depth: u8) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        {
            return Some(path);
        }
        if path.is_dir()
            && let Some(found) = find_exe_recursive(&path, target, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let maj = parts.next()?.parse().ok()?;
    let min = parts.next().unwrap_or("0").parse().ok()?;
    let pat = parts.next().unwrap_or("0").parse().ok()?;
    Some((maj, min, pat))
}

fn is_newer_version(latest_tag: &str, current_ver: &str) -> bool {
    match (parse_semver(latest_tag), parse_semver(current_ver)) {
        (Some(lat), Some(cur)) => lat > cur,
        _ => false,
    }
}

fn parse_sha256_for_asset(sums_txt: &str, asset_name: &str) -> Option<String> {
    for line in sums_txt.lines() {
        let mut cols = line.split_whitespace();
        let hash = cols.next()?;
        let name = cols.next()?.trim_start_matches('*');
        if name.eq_ignore_ascii_case(asset_name)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Parses `roles.json` from `rustcloud-app/roles` (`{ "<soundcloud_user_id>": { "tier": "supporter" } }`).
pub fn parse_roles_json(raw: &str) -> std::collections::HashMap<u64, String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return std::collections::HashMap::new();
    };
    let obj = val
        .get("roles")
        .and_then(|v| v.as_object())
        .or_else(|| val.as_object());
    let Some(obj) = obj else {
        return std::collections::HashMap::new();
    };
    let mut out = std::collections::HashMap::new();
    for (k, v) in obj {
        let Ok(uid) = k.trim().parse::<u64>() else {
            continue;
        };
        let tier = v
            .get("tier")
            .and_then(|t| t.as_str())
            .or_else(|| v.as_str())
            .map(str::trim)
            .filter(|t| matches!(*t, "founder" | "supporter" | "contributor"));
        if let Some(t) = tier {
            out.insert(uid, t.to_owned());
        }
    }
    out
}

/// Prevents Windows GUI builds (`windows_subsystem = "windows"`) from opening a console window
/// when spawning CLI children (`whisper-cli`, `sherpa-onnx`, `powershell`, `tar`).
fn hide_console(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

async fn check_github_update(api: &SoundCloudClient) -> Option<UpdateInfo> {
    let bytes = api.fetch_bytes(UPDATE_RELEASE_API).await.ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let tag = val.get("tag_name")?.as_str()?.trim().to_owned();
    if !is_newer_version(&tag, env!("CARGO_PKG_VERSION")) {
        return None;
    }
    let assets = val.get("assets")?.as_array()?;
    let zip_url = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("rustcloud-win-x64.zip"))
        })
        .and_then(|a| a.get("browser_download_url"))
        .and_then(|v| v.as_str())?
        .to_owned();
    let sha256_url = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("SHA256SUMS.txt"))
        })
        .and_then(|a| a.get("browser_download_url"))
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let body = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_owned();
    Some(UpdateInfo {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        tag,
        body,
        zip_url,
        sha256_url,
    })
}

async fn download_and_verify_update(
    info: &UpdateInfo,
    upd_dir: &std::path::Path,
    emit: &(impl Fn(BackendEvent) + Send + Sync),
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(upd_dir).map_err(|e| format!("mkdir updates: {e}"))?;
    let zip_path = upd_dir.join(format!("rustcloud-{}.zip", info.tag));
    rustcloud_api::download_file_streaming(&info.zip_url, &zip_path, |frac| {
        emit(BackendEvent::UpdateProgress {
            progress: frac.clamp(0.02, 0.96),
            done_path: None,
            error: None,
        });
    })
    .await?;
    if let Some(ref sums_url) = info.sha256_url {
        let sums_path = upd_dir.join("SHA256SUMS.txt");
        rustcloud_api::download_file_streaming(sums_url, &sums_path, |_| {}).await?;
        let sums_txt =
            std::fs::read_to_string(&sums_path).map_err(|e| format!("read sha256: {e}"))?;
        if let Some(expected) = parse_sha256_for_asset(&sums_txt, "rustcloud-win-x64.zip") {
            let bytes = std::fs::read(&zip_path).map_err(|e| format!("read zip: {e}"))?;
            let actual = sha256_hex(&bytes);
            if actual != expected {
                let _ = std::fs::remove_file(&zip_path);
                return Err("SHA-256 mismatch — файл обновления удалён".to_owned());
            }
        }
    }
    Ok(zip_path)
}

fn launch_update_swap(zip_path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let parent = exe
            .parent()
            .ok_or_else(|| "exe has no parent dir".to_owned())?;
        let stage = zip_path
            .parent()
            .unwrap_or(parent)
            .join("rustcloud-extracted");
        let _ = std::fs::remove_dir_all(&stage);
        let auth_src = stage.join("rustcloud-auth.exe");
        let auth_dst = exe
            .parent()
            .map(|d| d.join("rustcloud-auth.exe"))
            .unwrap_or_else(|| PathBuf::from("rustcloud-auth.exe"));
        let script = format!(
            "Start-Sleep -Milliseconds 900; \
             Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force; \
             Copy-Item -LiteralPath '{}' -Destination '{}' -Force; \
             if (Test-Path -LiteralPath '{}') {{ Copy-Item -LiteralPath '{}' -Destination '{}' -Force }}; \
             Start-Process -FilePath '{}'",
            zip_path.display(),
            stage.display(),
            stage.join("rustcloud-app.exe").display(),
            exe.display(),
            auth_src.display(),
            auth_src.display(),
            auth_dst.display(),
            exe.display()
        );
        let mut ps = std::process::Command::new("powershell");
        hide_console(&mut ps);
        ps.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .spawn()
            .map_err(|e| format!("spawn updater: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = zip_path;
        Err("Автоустановка доступна только на Windows".to_owned())
    }
}

fn find_vocal_sep_cli(models_dir: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    let model = models_dir.join(VOCAL_SEP_MODEL_FILE);
    if !model.is_file() {
        return None;
    }
    let sherpa_dir = models_dir.join("sherpa");
    let bin = find_exe_recursive(&sherpa_dir, "sherpa-onnx-offline-source-separation.exe", 4)?;
    Some((bin, model))
}

async fn download_vocal_sep_bundle(
    api: &SoundCloudClient,
    models_dir: &std::path::Path,
    emit: &(impl Fn(BackendEvent) + Send + Sync),
) -> Result<(), String> {
    std::fs::create_dir_all(models_dir).map_err(|e| format!("mkdir models: {e}"))?;
    let model_path = models_dir.join(VOCAL_SEP_MODEL_FILE);
    if !model_path.is_file() {
        rustcloud_api::download_file_streaming(VOCAL_SEP_MODEL_URL, &model_path, |frac| {
            emit(BackendEvent::VocalSepStatus {
                installed: false,
                downloading: true,
                progress: (frac * 0.80).clamp(0.02, 0.80),
                note: Some("Загрузка UVR_MDXNET_1_9703.onnx...".to_owned()),
            });
        })
        .await?;
    }
    if find_exe_recursive(
        &models_dir.join("sherpa"),
        "sherpa-onnx-offline-source-separation.exe",
        4,
    )
    .is_none()
    {
        download_gigaam_bundle(api, models_dir, &|ev| {
            if let BackendEvent::WhisperStatus { progress, note, .. } = ev {
                emit(BackendEvent::VocalSepStatus {
                    installed: false,
                    downloading: true,
                    progress: (0.80 + progress * 0.20).clamp(0.80, 0.99),
                    note,
                });
            }
        })
        .await?;
    }
    Ok(())
}

fn separate_vocals_if_possible(
    track_id: u64,
    bin: &std::path::Path,
    model: &std::path::Path,
    input_wav: &std::path::Path,
) -> Result<PathBuf, String> {
    let out_vocals = std::env::temp_dir().join(format!("rustcloud-vocals-{track_id}.wav"));
    let out_acc = std::env::temp_dir().join(format!("rustcloud-acc-{track_id}.wav"));
    let mut cmd = std::process::Command::new(bin);
    hide_console(&mut cmd);
    if let Some(parent) = bin.parent().filter(|p| !p.as_os_str().is_empty()) {
        cmd.current_dir(parent);
    }
    let status = cmd
        .arg(format!("--uvr-model={}", model.display()))
        .arg(format!("--input-wav={}", input_wav.display()))
        .arg(format!("--output-vocals-wav={}", out_vocals.display()))
        .arg(format!("--output-accompaniment-wav={}", out_acc.display()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("vocal-sep spawn: {e}"))?;
    let _ = std::fs::remove_file(&out_acc);
    if status.success() && out_vocals.is_file() {
        Ok(out_vocals)
    } else {
        let _ = std::fs::remove_file(&out_vocals);
        Err(format!("vocal-sep exited with {status}"))
    }
}

fn find_gigaam_cli(models_dir: &std::path::Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let model = models_dir.join(GIGAAM_MODEL_FILE);
    let tokens = models_dir.join(GIGAAM_TOKENS_FILE);
    if !model.is_file() || !tokens.is_file() {
        return None;
    }
    let sherpa_dir = models_dir.join("sherpa");
    let bin = find_exe_recursive(&sherpa_dir, "sherpa-onnx-offline.exe", 4).or_else(|| {
        let direct = models_dir.join("sherpa-onnx-offline.exe");
        direct.is_file().then_some(direct)
    })?;
    Some((bin, model, tokens))
}

async fn download_gigaam_bundle(
    api: &SoundCloudClient,
    models_dir: &std::path::Path,
    emit: &(impl Fn(BackendEvent) + Send + Sync),
) -> Result<(), String> {
    std::fs::create_dir_all(models_dir).map_err(|e| format!("mkdir models: {e}"))?;
    let model_path = models_dir.join(GIGAAM_MODEL_FILE);
    if !model_path.is_file() {
        rustcloud_api::download_file_streaming(WhisperModel::GigaAmV3.url(), &model_path, |frac| {
            emit(BackendEvent::WhisperStatus {
                installed: false,
                downloading: true,
                progress: (frac * 0.65).clamp(0.02, 0.65),
                note: Some("Загрузка GigaAM v3 INT8...".to_owned()),
            });
        })
        .await?;
    }
    let tokens_path = models_dir.join(GIGAAM_TOKENS_FILE);
    if !tokens_path.is_file() {
        rustcloud_api::download_file_streaming(GIGAAM_TOKENS_URL, &tokens_path, |_| {}).await?;
    }
    if find_gigaam_cli(models_dir).is_none() {
        emit(BackendEvent::WhisperStatus {
            installed: false,
            downloading: true,
            progress: 0.68,
            note: Some("Загрузка sherpa-onnx...".to_owned()),
        });
        let meta_bytes = api
            .fetch_bytes(SHERPA_RELEASE_API)
            .await
            .map_err(|e| format!("sherpa release query failed: {e}"))?;
        let meta: serde_json::Value =
            serde_json::from_slice(&meta_bytes).map_err(|e| format!("sherpa json: {e}"))?;
        let archive_url = pick_sherpa_windows_x64_url(&meta)
            .ok_or_else(|| "sherpa-onnx Windows x64 archive not found".to_owned())?;
        let archive_path = models_dir.join("sherpa-onnx-win-x64.tar.bz2");
        rustcloud_api::download_file_streaming(&archive_url, &archive_path, |frac| {
            emit(BackendEvent::WhisperStatus {
                installed: false,
                downloading: true,
                progress: (0.68 + frac * 0.27).clamp(0.68, 0.95),
                note: Some("Загрузка sherpa-onnx...".to_owned()),
            });
        })
        .await?;
        let sherpa_dir = models_dir.join("sherpa");
        std::fs::create_dir_all(&sherpa_dir).map_err(|e| format!("mkdir sherpa: {e}"))?;
        let mut tar = std::process::Command::new("tar");
        hide_console(&mut tar);
        let status = tar
            .args([
                "-xf",
                &archive_path.to_string_lossy(),
                "-C",
                &sherpa_dir.to_string_lossy(),
            ])
            .status()
            .map_err(|e| format!("tar extract failed: {e}"))?;
        let _ = std::fs::remove_file(&archive_path);
        if !status.success() {
            return Err("Не удалось распаковать sherpa-onnx".to_owned());
        }
    }
    Ok(())
}

fn write_pcm16_wav(path: &std::path::Path, samples: &[i16], rate: u32) -> Result<(), String> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&rate.to_le_bytes());
    buf.extend_from_slice(&(rate * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, buf).map_err(|e| format!("write chunk wav: {e}"))
}

fn parse_sherpa_json_to_lines(
    json_line: &str,
    chunk_start_ms: u32,
    chunk_end_ms: u32,
) -> Vec<LyricLine> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_line.trim()) else {
        return Vec::new();
    };
    let tokens = val.get("tokens").and_then(|v| v.as_array());
    let timestamps = val.get("timestamps").and_then(|v| v.as_array());
    let mut words: Vec<rustcloud_core::LyricWord> = Vec::new();

    if let (Some(toks), Some(tss)) = (tokens, timestamps)
        && !toks.is_empty()
        && toks.len() == tss.len()
    {
        let mut cur_text = String::new();
        let mut cur_start_ms: Option<u32> = None;
        let flush_word = |words: &mut Vec<rustcloud_core::LyricWord>,
                          cur_text: &mut String,
                          cur_start_ms: &mut Option<u32>,
                          next_ms: u32| {
            let trimmed = cur_text.trim();
            if !trimmed.is_empty()
                && let Some(ws) = cur_start_ms.take()
            {
                let end = next_ms.max(ws + 80).min(ws + 1_200);
                words.push(rustcloud_core::LyricWord {
                    start_ms: ws,
                    end_ms: end,
                    text: trimmed.to_owned(),
                });
            }
            cur_text.clear();
        };
        for (tok_v, ts_v) in toks.iter().zip(tss.iter()) {
            let tok = tok_v.as_str().unwrap_or("");
            if tok.is_empty() || tok == "<unk>" || tok == "<blk>" {
                continue;
            }
            let ts_ms = chunk_start_ms
                .saturating_add((ts_v.as_f64().unwrap_or(0.0).max(0.0) * 1000.0).round() as u32)
                .min(chunk_end_ms);
            let starts_word = tok.starts_with('\u{2581}') || tok.starts_with(' ');
            let piece = tok.trim_start_matches(['\u{2581}', ' ']);
            let is_punct = !piece.is_empty() && piece.chars().all(|c| !c.is_alphanumeric());
            if starts_word && !is_punct {
                flush_word(&mut words, &mut cur_text, &mut cur_start_ms, ts_ms);
                if !piece.is_empty() {
                    cur_text.push_str(piece);
                    cur_start_ms = Some(ts_ms);
                }
            } else if piece.is_empty() {
                flush_word(&mut words, &mut cur_text, &mut cur_start_ms, ts_ms);
            } else {
                if cur_start_ms.is_none() {
                    cur_start_ms = Some(ts_ms);
                }
                cur_text.push_str(piece);
            }
        }
        flush_word(&mut words, &mut cur_text, &mut cur_start_ms, chunk_end_ms);
        // Backfill tighter word end_ms from the actual start of the following word.
        for i in 0..words.len().saturating_sub(1) {
            let next_start = words[i + 1].start_ms;
            if next_start > words[i].start_ms {
                words[i].end_ms = next_start.min(words[i].start_ms + 1_200);
            }
        }
    }

    if words.is_empty() {
        let fallback_text = val
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if fallback_text.is_empty() || fallback_text.chars().all(|c| !c.is_alphanumeric()) {
            return Vec::new();
        }
        let first_ts = timestamps
            .and_then(|arr| arr.first())
            .and_then(|v| v.as_f64())
            .map(|sec| chunk_start_ms.saturating_add((sec.max(0.0) * 1000.0).round() as u32))
            .unwrap_or(chunk_start_ms)
            .min(chunk_end_ms);
        let raw_words: Vec<&str> = fallback_text.split_whitespace().collect();
        let span = chunk_end_ms.saturating_sub(first_ts).max(400);
        let step = span / raw_words.len().max(1) as u32;
        for (i, w) in raw_words.iter().enumerate() {
            let ws = first_ts + step * i as u32;
            words.push(rustcloud_core::LyricWord {
                start_ms: ws,
                end_ms: (ws + step).max(ws + 80),
                text: (*w).to_owned(),
            });
        }
    }

    // Group exact-timestamped words into crisp, singable .lrc phrase lines.
    let mut lines = Vec::new();
    let mut buf: Vec<rustcloud_core::LyricWord> = Vec::new();
    let flush_line = |lines: &mut Vec<LyricLine>, buf: &mut Vec<rustcloud_core::LyricWord>| {
        if buf.is_empty() {
            return;
        }
        let start_ms = buf[0].start_ms;
        let end_ms = buf
            .last()
            .map(|w| w.end_ms)
            .unwrap_or(start_ms + 400)
            .max(start_ms + 300);
        let text = buf
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if text.chars().any(char::is_alphanumeric) {
            lines.push(LyricLine {
                start_ms,
                end_ms,
                text,
                words: std::mem::take(buf),
            });
        } else {
            buf.clear();
        }
    };

    for i in 0..words.len() {
        let w = words[i].clone();
        buf.push(w);
        let next = words.get(i + 1);
        let line_start = buf[0].start_ms;
        let line_dur = buf.last().map(|x| x.end_ms).unwrap_or(line_start) - line_start;
        let line_chars: usize = buf.iter().map(|x| x.text.chars().count() + 1).sum();
        let last_txt = buf.last().map(|x| x.text.as_str()).unwrap_or("");
        let ends_sentence = last_txt.ends_with(['.', '!', '?', ';']);
        let ends_comma = last_txt.ends_with(',');
        let gap_ms = next
            .map(|n| n.start_ms.saturating_sub(buf.last().unwrap().start_ms))
            .unwrap_or(0);
        let should_break = next.is_none()
            || gap_ms >= 900 && buf.len() >= 2
            || ends_sentence && buf.len() >= 2
            || ends_comma && (buf.len() >= 6 || line_dur >= 2_600)
            || buf.len() >= 8
            || line_dur >= 4_200
            || line_chars >= 48;
        if should_break {
            flush_line(&mut lines, &mut buf);
        }
    }
    flush_line(&mut lines, &mut buf);
    lines
}

fn chunk_ranges_quiet_valley(samples: &[i16], rate: usize) -> Vec<(usize, usize)> {
    let target = rate * 22;
    let search = rate * 5 / 2; // +-2.5s around each 22s boundary
    let win = (rate / 5).max(1); // 200ms RMS window
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < samples.len() {
        if samples.len() - start <= target + search {
            ranges.push((start, samples.len()));
            break;
        }
        let center = start + target;
        let lo = center.saturating_sub(search).max(start + rate * 8);
        let hi = (center + search).min(samples.len().saturating_sub(win));
        let mut best_pos = center;
        let mut best_energy = f64::MAX;
        let step = (win / 2).max(1);
        let mut pos = lo;
        while pos <= hi {
            let energy: f64 = samples[pos..pos + win]
                .iter()
                .map(|&s| (s as f64) * (s as f64))
                .sum();
            if energy < best_energy {
                best_energy = energy;
                best_pos = pos + win / 2;
            }
            pos += step;
        }
        ranges.push((start, best_pos));
        start = best_pos;
    }
    ranges
}

#[allow(clippy::too_many_arguments)]
fn run_gigaam_worker(
    track_id: u64,
    duration_sec: u32,
    bin: PathBuf,
    model: PathBuf,
    tokens: PathBuf,
    align_plain: Option<LyricsDoc>,
    audio_path: PathBuf,
    delete_after: bool,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    emit: impl Fn(BackendEvent) + Send + Sync + 'static,
    save_tx: mpsc::Sender<(u64, LyricsDoc)>,
) {
    use std::process::{Command, Stdio};

    struct TempGuard(Option<PathBuf>);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let _guard = TempGuard(delete_after.then(|| audio_path.clone()));

    let wav_bytes = match std::fs::read(&audio_path) {
        Ok(b) if b.len() > 44 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE" => b,
        Ok(raw) => {
            let ext = audio_path.extension().and_then(|e| e.to_str());
            let Ok((pcm, rate)) = rustcloud_audio::decode_to_pcm(raw, ext) else {
                emit(BackendEvent::LyricsUpdated {
                    track_id,
                    status: LyricsStatus::NotFound,
                });
                return;
            };
            let tmp = std::env::temp_dir().join(format!("rustcloud-gigaam-src-{track_id}.wav"));
            let _src_guard = TempGuard(Some(tmp.clone()));
            if write_wav_16k_mono(&tmp, &pcm, rate).is_err() {
                emit(BackendEvent::LyricsUpdated {
                    track_id,
                    status: LyricsStatus::NotFound,
                });
                return;
            }
            std::fs::read(&tmp).unwrap_or_default()
        }
        Err(_) => {
            emit(BackendEvent::LyricsUpdated {
                track_id,
                status: LyricsStatus::NotFound,
            });
            return;
        }
    };
    if wav_bytes.len() <= 44 {
        emit(BackendEvent::LyricsUpdated {
            track_id,
            status: LyricsStatus::NotFound,
        });
        return;
    }
    let samples: Vec<i16> = wav_bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let sample_rate = 16_000_usize;
    let total_ms = duration_sec.saturating_mul(1000).max(1);
    let ranges = chunk_ranges_quiet_valley(&samples, sample_rate);

    struct MultiTempGuard(Vec<PathBuf>);
    impl Drop for MultiTempGuard {
        fn drop(&mut self) {
            for p in self.0.drain(..) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let mut chunk_files: Vec<(PathBuf, u32, u32)> = Vec::new();
    let mut guard_paths = Vec::new();
    for (ci, (s0, s1)) in ranges.into_iter().enumerate() {
        let chunk = &samples[s0..s1];
        let rms = (chunk
            .iter()
            .map(|&s| (s as f32 / 32768.0).powi(2))
            .sum::<f32>()
            / chunk.len().max(1) as f32)
            .sqrt();
        if rms < 0.008 {
            continue;
        }
        let cpath = std::env::temp_dir().join(format!("rustcloud-gigaam-{track_id}-{ci}.wav"));
        if write_pcm16_wav(&cpath, chunk, sample_rate as u32).is_ok() {
            let start_ms = ((s0 * 1000) / sample_rate) as u32;
            let end_ms = ((s1 * 1000) / sample_rate) as u32;
            guard_paths.push(cpath.clone());
            chunk_files.push((cpath, start_ms, end_ms));
        }
    }
    let _chunks_guard = MultiTempGuard(guard_paths);
    if chunk_files.is_empty() {
        emit(BackendEvent::LyricsUpdated {
            track_id,
            status: LyricsStatus::NotFound,
        });
        return;
    }

    // Load gigaam_v3_e2e_ctc_int8.onnx ONCE and decode every chunk in a single process.
    let mut cmd = Command::new(&bin);
    hide_console(&mut cmd);
    if let Some(parent) = bin.parent().filter(|p| !p.as_os_str().is_empty()) {
        cmd.current_dir(parent);
    }
    cmd.arg(format!("--nemo-ctc-model={}", model.display()))
        .arg(format!("--tokens={}", tokens.display()))
        .arg("--num-threads=4");
    for (path, _, _) in &chunk_files {
        cmd.arg(path);
    }
    let mut child = match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(err) => {
            logger::log_error("lyrics", &format!("gigaam spawn failed: {err}"));
            emit(BackendEvent::LyricsUpdated {
                track_id,
                status: LyricsStatus::NotFound,
            });
            return;
        }
    };

    use std::io::{BufRead, BufReader};
    let total_chunks = chunk_files.len().max(1);
    let mut lines = Vec::new();
    let mut json_idx = 0usize;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut raw = Vec::new();
        while reader.read_until(b'\n', &mut raw).unwrap_or(0) > 0 {
            let text_line = String::from_utf8_lossy(&raw).into_owned();
            raw.clear();
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                emit(BackendEvent::LyricsUpdated {
                    track_id,
                    status: LyricsStatus::NotFound,
                });
                return;
            }
            if text_line.trim_start().starts_with('{')
                && let Some((_, start_ms, end_ms)) = chunk_files.get(json_idx)
            {
                let parsed = parse_sherpa_json_to_lines(&text_line, *start_ms, *end_ms);
                lines.extend(parsed);
                json_idx += 1;
                let progress = (json_idx as f32 / total_chunks as f32).clamp(0.05, 0.98);
                emit(BackendEvent::LyricsUpdated {
                    track_id,
                    status: LyricsStatus::Transcribing {
                        progress,
                        lines: lines.clone(),
                    },
                });
            }
        }
    }
    let _ = child.wait();
    if lines.is_empty() {
        logger::log_error(
            "lyrics",
            &format!("gigaam produced 0 lines for track {track_id}"),
        );
        emit(BackendEvent::LyricsUpdated {
            track_id,
            status: LyricsStatus::NotFound,
        });
        return;
    }
    let doc = if let Some(plain) = align_plain {
        rustcloud_core::align_plain_to_whisper(&plain, &lines, total_ms)
    } else {
        let raw_lrc = LyricsDoc::lines_to_lrc(&lines);
        LyricsDoc {
            source: "gigaam".to_owned(),
            synced: true,
            raw_lrc,
            lines,
        }
    };
    let _ = save_tx.send((track_id, doc.clone()));
    emit(BackendEvent::LyricsUpdated {
        track_id,
        status: LyricsStatus::Ready(doc),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_waveform_scales_to_visual_range() {
        let bars = normalize_waveform(&[0, 50, 100, 25], 4);
        assert_eq!(bars.len(), 4);
        assert!((bars[0] - 0.14).abs() < 0.001);
        assert!((bars[2] - 0.96).abs() < 0.001);
        assert!(bars.iter().all(|&b| (0.14..=0.96).contains(&b)));
    }

    #[test]
    fn format_compact_abbreviates_counts() {
        assert_eq!(format_compact(950), "950");
        assert_eq!(format_compact(142_000), "142.0K");
        assert_eq!(format_compact(2_500_000), "2.5M");
    }

    #[test]
    fn reorder_tracks_by_ids_preserves_mix_order() {
        let make = |id: u64, title: &str| ApiTrack {
            id,
            title: title.to_owned(),
            ..Default::default()
        };
        let unordered = vec![make(30, "third"), make(10, "first"), make(20, "second")];
        let ordered = reorder_tracks_by_ids(&[10, 99, 20, 30], unordered);
        let ids: Vec<u64> = ordered.into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![10, 20, 30]);
    }

    #[test]
    fn local_playlist_ids_are_monotonic_and_isolated() {
        let first = next_local_playlist_id(&[]);
        assert_eq!(first, LOCAL_PLAYLIST_ID_BASE);
        let second =
            next_local_playlist_id(&[(first, "Night".to_owned(), String::new(), 0xFF5500)]);
        assert_eq!(second, LOCAL_PLAYLIST_ID_BASE + 1);
    }

    #[test]
    fn pick_whisper_windows_x64_url_skips_empty_latest_release() {
        let json = serde_json::json!([
            { "tag_name": "v1.9.6", "assets": [] },
            {
                "tag_name": "b5907",
                "assets": [
                    {
                        "name": "whisper-cublas-12.4.0-bin-x64.zip",
                        "browser_download_url": "https://example.test/cuda.zip"
                    },
                    {
                        "name": "whisper-bin-x64.zip",
                        "browser_download_url": "https://example.test/cpu.zip"
                    }
                ]
            }
        ]);
        assert_eq!(
            pick_whisper_windows_x64_url(&json).as_deref(),
            Some("https://example.test/cpu.zip")
        );
    }

    #[test]
    fn write_wav_16k_mono_writes_valid_pcm_header() {
        let path = std::env::temp_dir().join("rustcloud-wav-test.wav");
        let stereo = vec![0.0_f32; 48_000 * 2]; // 1 second stereo @ 48 kHz
        write_wav_16k_mono(&path, &stereo, 48_000).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            16_000
        );
        assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
        let data_len = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
        assert_eq!(data_len, 16_000 * 2);
    }

    #[test]
    fn write_wav_16k_mono_attenuates_sub_bass_and_normalizes_peaks() {
        let rate = 48_000_u32;
        let half = rate as usize / 2;
        let path = std::env::temp_dir().join("rustcloud-wav-dsp-test.wav");
        let mut stereo = Vec::with_capacity(rate as usize * 2);
        // First 0.5 s: 40 Hz sub-bass at 0.6. Second 0.5 s: 1 kHz vocal tone at 0.6.
        for i in 0..half {
            let s = (2.0 * std::f32::consts::PI * 40.0 * i as f32 / rate as f32).sin() * 0.6;
            stereo.push(s);
            stereo.push(s);
        }
        for i in 0..half {
            let s = (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / rate as f32).sin() * 0.6;
            stereo.push(s);
            stereo.push(s);
        }
        write_wav_16k_mono(&path, &stereo, rate).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let samples: Vec<f32> = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / 32767.0)
            .collect();
        let peak = samples.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        let rms =
            |slice: &[f32]| (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt();
        let low_rms = rms(&samples[3_000..7_500]);
        let mid_rms = rms(&samples[10_000..15_500]);
        assert!(peak <= 0.86, "expected peak <= 0.86, got {peak}");
        assert!(
            low_rms < mid_rms * 0.45,
            "expected 40 Hz sub-bass ({low_rms}) heavily attenuated vs 1 kHz ({mid_rms})"
        );
    }

    #[test]
    fn pick_sherpa_windows_x64_url_prefers_minsize_no_tts() {
        let json = serde_json::json!([
            {
                "assets": [
                    {
                        "name": "sherpa-onnx-v2.0.4-win-x64-shared-MD-Release.tar.bz2",
                        "browser_download_url": "https://example.test/full.tar.bz2"
                    },
                    {
                        "name": "sherpa-onnx-v2.0.4-win-x64-shared-MD-MinSizeRel-no-tts.tar.bz2",
                        "browser_download_url": "https://example.test/minsize.tar.bz2"
                    }
                ]
            }
        ]);
        assert_eq!(
            pick_sherpa_windows_x64_url(&json).as_deref(),
            Some("https://example.test/minsize.tar.bz2")
        );
    }

    #[test]
    fn parse_sherpa_json_splits_sentencepiece_tokens_into_timed_lines() {
        let json = r#"{"text":"Привет мир. Как твои дела","tokens":["▁При","вет","▁мир",".","▁Как","▁твои","▁дела"],"timestamps":[0.2,0.5,0.8,1.0,2.4,2.7,3.1]}"#;
        let lines = parse_sherpa_json_to_lines(json, 10_000, 15_000);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Привет мир.");
        assert_eq!(lines[0].start_ms, 10_200);
        assert_eq!(lines[1].text, "Как твои дела");
        assert_eq!(lines[1].start_ms, 12_400);
        assert_eq!(lines[1].words.len(), 3);
    }

    #[test]
    fn chunk_ranges_quiet_valley_splits_near_silence() {
        let rate = 16_000_usize;
        let mut samples = vec![10_000_i16; rate * 30];
        // Insert a clear silence valley at 21.0..21.4s.
        for s in &mut samples[rate * 21..rate * 21 + rate * 2 / 5] {
            *s = 0;
        }
        let ranges = chunk_ranges_quiet_valley(&samples, rate);
        assert_eq!(ranges.len(), 2);
        assert!((ranges[0].1 as isize - (rate * 21 + rate / 5) as isize).abs() < rate as isize / 2);
    }

    #[test]
    fn semver_and_sha256_helpers_work() {
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.0.9", "0.1.0"));

        let hash = "a".repeat(64);
        let sums = format!("{hash}  rustcloud-win-x64.zip\n");
        assert_eq!(
            parse_sha256_for_asset(&sums, "rustcloud-win-x64.zip").as_deref(),
            Some(hash.as_str())
        );
        assert_eq!(parse_sha256_for_asset(&sums, "other.zip"), None);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parse_roles_json_filters_valid_tiers_and_ids() {
        let raw = r#"{
            "roles": {
                "101": { "tier": "founder" },
                "202": { "tier": "supporter" },
                "303": { "tier": "contributor" },
                "404": { "tier": "unknown" },
                "not_a_number": { "tier": "supporter" }
            }
        }"#;
        let map = parse_roles_json(raw);
        assert_eq!(map.get(&101).map(String::as_str), Some("founder"));
        assert_eq!(map.get(&202).map(String::as_str), Some("supporter"));
        assert_eq!(map.get(&303).map(String::as_str), Some("contributor"));
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn write_lrc_file_sanitizes_name_and_persists_content() {
        let base = std::env::temp_dir().join(format!(
            "rustcloud-lrc-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = write_lrc_file(&base, "A/B:C", "Track?*1", "[00:01.00] hello\n").unwrap();
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("A_B_C - Track__1.lrc")
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[00:01.00] hello\n"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

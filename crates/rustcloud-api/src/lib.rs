//! SoundCloud API v2 client for RustCloud.
//!
//! Features:
//! - Guest mode with automatic `client_id` extraction from the public
//!   SoundCloud web bundle, atomic local caching, and auto-refresh on HTTP
//!   401/403.
//! - Optional OAuth mode (`Authorization: OAuth <token>`) for `/me`, feed,
//!   likes, playlists, follow and comment actions.
//! - Typed models for tracks, users, playlists, comments, waveforms, charts,
//!   feed activities and streams (HLS/progressive, MP3/Opus/AAC).
//! - HLS `.m3u8` master/media playlist parsing helpers.
//! - Exponential backoff with `Retry-After`, bounded concurrency, timeouts and
//!   cooperative request cancellation.
//!
//! Secrets (`oauth_token`) never appear in `Debug` output or error messages.
//!
//! ```no_run
//! use rustcloud_api::{DEFAULT_BASE_URL, SoundCloudClient};
//!
//! # async fn demo() -> rustcloud_api::Result<()> {
//! let client = SoundCloudClient::new(DEFAULT_BASE_URL)?;
//! let results = client.search_tracks("midnight signal", 10).await?;
//! for track in results.collection {
//!     println!("{} - {}", track.artist_name(), track.title);
//! }
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]

mod cancel;
mod client;
mod client_id;
mod error;
mod hls;
mod lyrics;
mod models;
mod provider;
mod retry;
mod url;

pub use cancel::CancellationToken;
pub use client::{
    ClientConfig, DEFAULT_BASE_URL, SoundCloudClient, core_genre_urn, default_client_id_cache_path,
    genre_urn,
};
pub use client_id::{
    ClientIdCache, extract_asset_script_urls, extract_client_id, extract_client_id_from_js,
    extract_script_urls, is_valid_client_id,
};
pub use error::{ApiError, Result};
pub use hls::{parse_m3u8_segments, parse_m3u8_variant_url};
pub use lyrics::{download_file_streaming, fetch_online_lyrics};
pub use models::{
    ApiCollection, ApiComment, ApiLikeEntry, ApiPlayHistoryItem, ApiPlaylist, ApiResolved,
    ApiSelection, ApiSelectionItem, ApiSelectionItems, ApiStreamEntry, ApiStreamUrl, ApiTrack,
    ApiTrackMedia, ApiTranscoding, ApiTranscodingFormat, ApiUser, ApiWaveform, ChartSection,
    Charts, Comment, FeedItem, FeedOrigin, Playlist, ResolvedResource, SearchItem, SearchResults,
    StreamInfo, StreamProtocol, Streams, Track, TrackMedia, Transcoding, TranscodingFormat, User,
    Waveform, parse_charts, parse_collection, parse_feed_item, parse_resolved, parse_search_item,
    upgrade_artwork_url,
};
pub use provider::MusicProvider;
pub use retry::{RetryPolicy, parse_retry_after};
pub use url::{is_soundcloud_url, normalize_soundcloud_url};

pub use rustcloud_core::{StreamCodec, TrackId};

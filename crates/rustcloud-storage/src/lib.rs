//! SQLite WAL metadata cache, atomic LRU disk cache, and OS Keyring secret store.
//!
//! This crate provides the persistence foundation for RustCloud:
//!
//! - [`Database`] — SQLite in WAL mode with migrations for tracks, artists,
//!   playlists, history, likes cache, cache index, offline downloads, loudness
//!   metadata, and settings.
//! - [`DiskCache`] — content-addressed atomic disk cache with LRU eviction and a
//!   separate, non-evictable offline directory.
//! - [`KeyringStore`] — OS Keyring secret storage for the SoundCloud OAuth
//!   token. Secrets are never written to SQLite or disk cache files.

#![forbid(unsafe_code)]

mod cache;
mod db;
mod error;
mod models;
mod secrets;

pub use cache::{
    CacheEntryInfo, DEFAULT_CACHE_LIMIT_BYTES, DiskCache, EvictionReport, cache_file_name,
};
pub use db::{Database, SCHEMA_VERSION};
pub use error::{Result, StorageError};
pub use models::{
    ArtistRecord, CacheEntryRecord, CacheKind, HistoryEntry, LoudnessMeta, OfflineDownload,
    OfflineStatus, PlaylistRecord, TrackRecord,
};
pub use secrets::{
    KEYRING_SERVICE, KeyringStore, MemorySecretStore, OAUTH_TOKEN_ACCOUNT, SecretStore,
};

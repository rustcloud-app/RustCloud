//! Error types for storage, disk cache, and secret operations.

use thiserror::Error;

/// Convenience result alias for all `rustcloud-storage` operations.
pub type Result<T> = std::result::Result<T, StorageError>;

/// Every failure that can originate from the storage layer.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Underlying SQLite failure.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Filesystem failure while reading or writing cache files.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization failure for settings or the cache index.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// OS Keyring failure (the message never contains the secret value).
    #[error("keyring error: {0}")]
    Keyring(String),

    /// A SoundCloud identifier does not fit into SQLite's signed integer.
    #[error("identifier {0} does not fit into a signed 64-bit integer")]
    InvalidId(u64),

    /// Unexpected or corrupted row stored in SQLite.
    #[error("invalid stored data: {0}")]
    InvalidData(String),

    /// The database was created by a newer, unsupported schema version.
    #[error("unsupported database schema version {0}")]
    UnsupportedSchema(i64),

    /// A cache key was empty or otherwise invalid.
    #[error("invalid cache key: {0}")]
    InvalidCacheKey(String),

    /// A single item cannot fit into the configured cache capacity.
    #[error("cache entry of {size} bytes exceeds cache limit of {limit} bytes")]
    CacheEntryTooLarge { size: u64, limit: u64 },

    /// The on-disk cache index could not be parsed.
    #[error("corrupt cache index: {0}")]
    CorruptCacheIndex(String),

    /// An empty secret was rejected before reaching the OS Keyring.
    #[error("invalid secret: {0}")]
    InvalidSecret(String),

    /// Attempted to persist a secret key inside SQLite instead of the OS Keyring.
    #[error("secret key `{0}` must be stored in OS Keyring, not SQLite")]
    ForbiddenSecretKey(String),
}

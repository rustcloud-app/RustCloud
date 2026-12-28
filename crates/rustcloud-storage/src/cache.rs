//! Atomic disk cache with an LRU eviction policy and a separate offline area.
//!
//! Cache entries live under `<root>/cache` and are addressed by a deterministic
//! 128-bit hash of their key. Offline downloads live under `<root>/offline` and
//! are never considered by LRU eviction.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::{Result, StorageError};
use crate::models::CacheKind;

/// Default disk cache capacity: 2 GiB.
pub const DEFAULT_CACHE_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

const INDEX_VERSION: u32 = 1;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Summary of an LRU eviction pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EvictionReport {
    pub entries_removed: usize,
    pub bytes_freed: u64,
}

/// Public metadata about a cached item (without exposing its contents).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntryInfo {
    pub key: String,
    pub kind: CacheKind,
    pub size_bytes: u64,
    /// Monotonic logical access stamp used for LRU ordering.
    pub last_access: u64,
}

#[derive(Debug, Clone, Copy)]
struct CacheEntryState {
    kind: CacheKind,
    size_bytes: u64,
    last_access: u64,
}

struct CacheState {
    max_bytes: u64,
    next_access: u64,
    entries: BTreeMap<String, CacheEntryState>,
    total_bytes: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheIndexFile {
    version: u32,
    next_access: u64,
    entries: Vec<CacheIndexEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheIndexEntry {
    key: String,
    kind: CacheKind,
    size_bytes: u64,
    last_access: u64,
}

/// LRU disk cache with atomic writes and a non-evictable offline directory.
pub struct DiskCache {
    root: PathBuf,
    cache_dir: PathBuf,
    offline_dir: PathBuf,
    index_path: PathBuf,
    state: Mutex<CacheState>,
}

impl std::fmt::Debug for DiskCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiskCache")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl DiskCache {
    /// Opens or creates a disk cache under `root` with an explicit byte limit.
    pub fn new(root: impl AsRef<Path>, max_bytes: u64) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let cache_dir = root.join("cache");
        let offline_dir = root.join("offline");
        fs::create_dir_all(&cache_dir)?;
        fs::create_dir_all(&offline_dir)?;
        let index_path = cache_dir.join("index.json");

        let mut state = CacheState {
            max_bytes,
            next_access: 0,
            entries: BTreeMap::new(),
            total_bytes: 0,
        };

        if index_path.exists() {
            let raw = fs::read(&index_path)?;
            let index: CacheIndexFile = serde_json::from_slice(&raw)
                .map_err(|err| StorageError::CorruptCacheIndex(err.to_string()))?;
            if index.version != INDEX_VERSION {
                return Err(StorageError::CorruptCacheIndex(format!(
                    "unsupported cache index version {}",
                    index.version
                )));
            }
            state.next_access = index.next_access;
            for entry in index.entries {
                if entry.key.is_empty() {
                    continue;
                }
                let path = cache_dir.join(hash_key(&entry.key));
                let size = match fs::metadata(&path) {
                    Ok(meta) if meta.is_file() => meta.len(),
                    _ => continue,
                };
                if let Some(old) = state.entries.insert(
                    entry.key,
                    CacheEntryState {
                        kind: entry.kind,
                        size_bytes: size,
                        last_access: entry.last_access,
                    },
                ) {
                    state.total_bytes = state.total_bytes.saturating_sub(old.size_bytes);
                }
                state.total_bytes = state.total_bytes.saturating_add(size);
                state.next_access = state.next_access.max(entry.last_access.saturating_add(1));
            }
        }

        let cache = Self {
            root,
            cache_dir,
            offline_dir,
            index_path,
            state: Mutex::new(state),
        };

        {
            let mut state = cache.lock_state()?;
            if state.total_bytes > state.max_bytes {
                cache.evict_locked(&mut state)?;
                cache.persist_locked(&state)?;
            }
        }
        Ok(cache)
    }

    /// Opens a cache with the default 2 GiB limit.
    pub fn with_default_limit(root: impl AsRef<Path>) -> Result<Self> {
        Self::new(root, DEFAULT_CACHE_LIMIT_BYTES)
    }

    /// Base directory containing `cache/` and `offline/`.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Directory holding evictable cache files and `index.json`.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Directory holding offline files that are never evicted.
    pub fn offline_dir(&self) -> &Path {
        &self.offline_dir
    }

    /// Configured byte limit.
    pub fn max_bytes(&self) -> Result<u64> {
        Ok(self.lock_state()?.max_bytes)
    }

    /// Changes the byte limit and immediately evicts entries if necessary.
    pub fn set_max_bytes(&self, max_bytes: u64) -> Result<EvictionReport> {
        let mut state = self.lock_state()?;
        state.max_bytes = max_bytes;
        let report = self.evict_locked(&mut state)?;
        self.persist_locked(&state)?;
        Ok(report)
    }

    /// Total bytes currently tracked in the cache directory.
    pub fn total_bytes(&self) -> Result<u64> {
        Ok(self.lock_state()?.total_bytes)
    }

    /// Number of entries currently tracked in the cache directory.
    pub fn len(&self) -> Result<usize> {
        Ok(self.lock_state()?.entries.len())
    }

    /// Returns true when the cache index contains no entries.
    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.lock_state()?.entries.is_empty())
    }

    /// Returns metadata for a single cached key.
    pub fn entry(&self, key: &str) -> Result<Option<CacheEntryInfo>> {
        validate_key(key)?;
        let state = self.lock_state()?;
        Ok(state.entries.get(key).map(|entry| CacheEntryInfo {
            key: key.to_owned(),
            kind: entry.kind,
            size_bytes: entry.size_bytes,
            last_access: entry.last_access,
        }))
    }

    /// Lists cache entries from least to most recently accessed.
    pub fn entries(&self) -> Result<Vec<CacheEntryInfo>> {
        let state = self.lock_state()?;
        let mut entries: Vec<CacheEntryInfo> = state
            .entries
            .iter()
            .map(|(key, entry)| CacheEntryInfo {
                key: key.clone(),
                kind: entry.kind,
                size_bytes: entry.size_bytes,
                last_access: entry.last_access,
            })
            .collect();
        entries.sort_by(|a, b| {
            a.last_access
                .cmp(&b.last_access)
                .then_with(|| a.key.cmp(&b.key))
        });
        Ok(entries)
    }

    /// Returns whether `key` is present in the cache index.
    pub fn contains(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        Ok(self.lock_state()?.entries.contains_key(key))
    }

    /// Stores `bytes` under `key` and enforces the LRU limit.
    pub fn put(&self, key: &str, kind: CacheKind, bytes: &[u8]) -> Result<()> {
        validate_key(key)?;
        let size = bytes.len() as u64;
        let mut state = self.lock_state()?;
        if size > state.max_bytes {
            return Err(StorageError::CacheEntryTooLarge {
                size,
                limit: state.max_bytes,
            });
        }
        let path = self.cache_dir.join(hash_key(key));
        atomic_write(&path, bytes)?;

        let access = state.next_access;
        state.next_access = state.next_access.saturating_add(1);
        if let Some(old) = state.entries.insert(
            key.to_owned(),
            CacheEntryState {
                kind,
                size_bytes: size,
                last_access: access,
            },
        ) {
            state.total_bytes = state.total_bytes.saturating_sub(old.size_bytes);
        }
        state.total_bytes = state.total_bytes.saturating_add(size);

        self.evict_locked(&mut state)?;
        self.persist_locked(&state)?;
        Ok(())
    }

    /// Reads a cached value and marks it as most recently used.
    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        validate_key(key)?;
        let path = self.cache_dir.join(hash_key(key));
        let mut state = self.lock_state()?;
        if !state.entries.contains_key(key) {
            return Ok(None);
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if let Some(old) = state.entries.remove(key) {
                    state.total_bytes = state.total_bytes.saturating_sub(old.size_bytes);
                }
                self.persist_locked(&state)?;
                return Ok(None);
            }
            Err(err) => return Err(err.into()),
        };

        let actual_size = bytes.len() as u64;
        let access = state.next_access;
        state.next_access = state.next_access.saturating_add(1);
        let previous_size = state
            .entries
            .get(key)
            .map(|entry| entry.size_bytes)
            .unwrap_or(0);
        state.total_bytes = state
            .total_bytes
            .saturating_sub(previous_size)
            .saturating_add(actual_size);
        if let Some(entry) = state.entries.get_mut(key) {
            entry.size_bytes = actual_size;
            entry.last_access = access;
        }
        // Keep `get()` read-only on SSD: in-memory `last_access` is flushed on the next write/evict.
        Ok(Some(bytes))
    }

    /// Removes a single cached entry and deletes its file.
    pub fn remove(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        let path = self.cache_dir.join(hash_key(key));
        let mut state = self.lock_state()?;
        let Some(entry) = state.entries.get(key).copied() else {
            return Ok(false);
        };
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        state.entries.remove(key);
        state.total_bytes = state.total_bytes.saturating_sub(entry.size_bytes);
        self.persist_locked(&state)?;
        Ok(true)
    }

    /// Evicts least recently used entries until the size fits the limit.
    pub fn evict(&self) -> Result<EvictionReport> {
        let mut state = self.lock_state()?;
        let report = self.evict_locked(&mut state)?;
        if report.entries_removed > 0 {
            self.persist_locked(&state)?;
        }
        Ok(report)
    }

    /// Removes every cached entry (offline files are untouched).
    pub fn clear(&self) -> Result<EvictionReport> {
        let mut state = self.lock_state()?;
        let mut report = EvictionReport {
            entries_removed: state.entries.len(),
            bytes_freed: state.total_bytes,
        };
        for key in state.entries.keys() {
            let path = self.cache_dir.join(hash_key(key));
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        state.entries.clear();
        state.total_bytes = 0;
        self.persist_locked(&state)?;
        if report.entries_removed == 0 {
            report.bytes_freed = 0;
        }
        Ok(report)
    }

    /// Total bytes tracked for a specific cache category (`Cover` or `Audio`).
    pub fn bytes_for_kind(&self, kind: CacheKind) -> Result<u64> {
        let state = self.lock_state()?;
        Ok(state
            .entries
            .values()
            .filter(|e| e.kind == kind)
            .map(|e| e.size_bytes)
            .sum())
    }

    /// Removes only entries matching `kind` (leaving other categories and `offline/` intact).
    pub fn clear_kind(&self, kind: CacheKind) -> Result<EvictionReport> {
        let mut state = self.lock_state()?;
        let keys: Vec<String> = state
            .entries
            .iter()
            .filter(|(_, e)| e.kind == kind)
            .map(|(k, _)| k.clone())
            .collect();
        let mut report = EvictionReport::default();
        for key in keys {
            if let Some(entry) = state.entries.remove(&key) {
                let path = self.cache_dir.join(hash_key(&key));
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err.into()),
                }
                state.total_bytes = state.total_bytes.saturating_sub(entry.size_bytes);
                report.entries_removed += 1;
                report.bytes_freed = report.bytes_freed.saturating_add(entry.size_bytes);
            }
        }
        if report.entries_removed > 0 {
            self.persist_locked(&state)?;
        }
        Ok(report)
    }

    /// Deletes every file inside `offline/` (explicit user action from Storage settings).
    pub fn clear_offline(&self) -> Result<EvictionReport> {
        let mut report = EvictionReport::default();
        let reader = match fs::read_dir(&self.offline_dir) {
            Ok(r) => r,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(report),
            Err(err) => return Err(err.into()),
        };
        for entry in reader {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let sz = entry.metadata()?.len();
                if fs::remove_file(entry.path()).is_ok() {
                    report.entries_removed += 1;
                    report.bytes_freed = report.bytes_freed.saturating_add(sz);
                }
            }
        }
        Ok(report)
    }

    // ------------------------------------------------------------------
    // Offline storage (never evicted by LRU)
    // ------------------------------------------------------------------

    /// Atomically stores an offline file under the offline directory.
    pub fn put_offline(&self, key: &str, bytes: &[u8]) -> Result<()> {
        validate_key(key)?;
        let path = self.offline_dir.join(hash_key(key));
        atomic_write(&path, bytes)?;
        Ok(())
    }

    /// Reads an offline file.
    pub fn get_offline(&self, key: &str) -> Result<Option<Vec<u8>>> {
        validate_key(key)?;
        let path = self.offline_dir.join(hash_key(key));
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Returns whether an offline file exists for `key`.
    pub fn contains_offline(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        Ok(self.offline_dir.join(hash_key(key)).is_file())
    }

    /// Removes an offline file.
    pub fn remove_offline(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        let path = self.offline_dir.join(hash_key(key));
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// Total size of all offline files, ignoring in-flight temp files.
    pub fn offline_total_bytes(&self) -> Result<u64> {
        let mut total = 0u64;
        let reader = match fs::read_dir(&self.offline_dir) {
            Ok(reader) => reader,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err.into()),
        };
        for entry in reader {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".tmp") || name.starts_with('.') {
                continue;
            }
            let file_type = entry.file_type()?;
            if file_type.is_file() {
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
        Ok(total)
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, CacheState>> {
        self.state
            .lock()
            .map_err(|_| StorageError::Io(io::Error::other("cache mutex poisoned")))
    }

    fn evict_locked(&self, state: &mut CacheState) -> Result<EvictionReport> {
        if state.total_bytes <= state.max_bytes {
            return Ok(EvictionReport::default());
        }
        let mut candidates: Vec<(u64, String)> = state
            .entries
            .iter()
            .map(|(key, entry)| (entry.last_access, key.clone()))
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let mut report = EvictionReport::default();
        for (_, key) in candidates {
            if state.total_bytes <= state.max_bytes {
                break;
            }
            let Some(entry) = state.entries.get(&key).copied() else {
                continue;
            };
            let path = self.cache_dir.join(hash_key(&key));
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            state.entries.remove(&key);
            state.total_bytes = state.total_bytes.saturating_sub(entry.size_bytes);
            report.entries_removed += 1;
            report.bytes_freed = report.bytes_freed.saturating_add(entry.size_bytes);
        }
        Ok(report)
    }

    fn persist_locked(&self, state: &CacheState) -> Result<()> {
        let index = CacheIndexFile {
            version: INDEX_VERSION,
            next_access: state.next_access,
            entries: state
                .entries
                .iter()
                .map(|(key, entry)| CacheIndexEntry {
                    key: key.clone(),
                    kind: entry.kind,
                    size_bytes: entry.size_bytes,
                    last_access: entry.last_access,
                })
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&index)?;
        atomic_write(&self.index_path, &bytes)?;
        Ok(())
    }
}

fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() {
        return Err(StorageError::InvalidCacheKey(
            "cache key must not be empty".to_owned(),
        ));
    }
    Ok(())
}

/// Deterministic 128-bit key hash rendered as 32 lowercase hex characters.
fn hash_key(key: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for (index, byte) in key.as_bytes().iter().enumerate() {
        h1 ^= u64::from(*byte);
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 ^= u64::from(*byte).wrapping_add(index as u64);
        h2 = h2.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h2 = h2.rotate_left(27);
    }
    format!("{h1:016x}{h2:016x}")
}

/// Writes `bytes` to a sibling `.tmp` file, syncs it, then renames into place.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "target path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "target path has no valid file name",
            )
        })?;
    let tmp_name = format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let tmp_path = parent.join(tmp_name);

    let write_result = (|| -> io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    if let Err(first_err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            if let Err(remove_err) = fs::remove_file(path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(remove_err.into());
            }
            if let Err(second_err) = fs::rename(&tmp_path, path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(second_err.into());
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(first_err.into());
        }
    }
    Ok(())
}

/// Exposes the deterministic file name helper for tests and diagnostics.
#[doc(hidden)]
pub fn cache_file_name(key: &str) -> String {
    hash_key(key)
}

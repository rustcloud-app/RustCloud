//! Integration tests for SQLite storage, LRU disk cache, and secret store invariants.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rustcloud_core::TrackId;
use rustcloud_storage::{
    CacheKind, Database, DiskCache, MemorySecretStore, SCHEMA_VERSION, SecretStore, StorageError,
    TrackRecord,
};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "rustcloud-storage-test-{}-{}-{n}",
        std::process::id(),
        label
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create temp test dir");
    path
}

fn sample_track(id: u64, title: &str) -> TrackRecord {
    TrackRecord {
        duration_sec: 258,
        genre: Some("Electronic".to_owned()),
        ..TrackRecord::new(TrackId(id), title, "kaito.fm")
    }
}

#[test]
fn sqlite_wal_mode_track_history_likes_and_secret_rejection() {
    let dir = temp_dir("db");
    let db = Database::open(dir.join("rustcloud.sqlite")).expect("open wal db");
    assert_eq!(db.schema_version().expect("schema version"), SCHEMA_VERSION);
    assert_eq!(
        db.journal_mode().expect("journal mode").to_lowercase(),
        "wal"
    );

    let tr = sample_track(101, "Midnight Signal");
    db.upsert_track(&tr).expect("upsert track");
    let loaded = db
        .get_track(TrackId(101))
        .expect("get track")
        .expect("track present");
    assert_eq!(loaded.title, "Midnight Signal");

    db.record_play(TrackId(101), 100, 12_000)
        .expect("history 1");
    db.record_play(TrackId(101), 200, 34_000)
        .expect("history 2");
    let hist = db.history(10).expect("history list");
    assert_eq!(hist.len(), 2);
    assert!(hist[0].played_at >= hist[1].played_at);

    db.set_liked(TrackId(101), true, 300).expect("like");
    assert!(db.is_liked(TrackId(101)).expect("is liked"));

    db.set_setting("theme", "soundcloud-dark")
        .expect("set theme");
    let theme: Option<String> = db.get_setting("theme").expect("get theme");
    assert_eq!(theme.as_deref(), Some("soundcloud-dark"));

    let err = db
        .set_setting_raw("oauth_token", "must-never-persist")
        .expect_err("oauth_token must be rejected");
    assert!(matches!(err, StorageError::ForbiddenSecretKey(_)));

    let err_upper = db
        .set_setting_raw("OAUTH_TOKEN", "must-never-persist")
        .expect_err("OAUTH_TOKEN must be rejected case-insensitively");
    assert!(matches!(err_upper, StorageError::ForbiddenSecretKey(_)));

    drop(db);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn disk_cache_evicts_oldest_non_pinned_and_preserves_offline_files() {
    let dir = temp_dir("lru");
    let cache = DiskCache::new(&dir, 10).expect("create cache");

    cache
        .put_offline("track-offline", b"0123456789abcdef")
        .expect("put offline larger than lru cap");
    cache
        .put("chunk-a", CacheKind::Audio, b"123456")
        .expect("put chunk-a");
    cache
        .put("chunk-b", CacheKind::Audio, b"abcdef")
        .expect("put chunk-b");

    // Touch `chunk-a` so `chunk-b` becomes LRU — wait, capacity 10 already evicted `chunk-a` on put!
    assert_eq!(cache.get("chunk-a").expect("get a"), None);
    assert_eq!(
        cache.get("chunk-b").expect("get b").as_deref(),
        Some(b"abcdef".as_slice())
    );
    assert_eq!(
        cache
            .get_offline("track-offline")
            .expect("get offline")
            .as_deref(),
        Some(b"0123456789abcdef".as_slice())
    );

    drop(cache);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn memory_secret_store_roundtrip_and_redacted_debug() {
    let store = MemorySecretStore::new();
    assert_eq!(store.get_oauth_token().expect("empty"), None);
    store
        .set_oauth_token("dummy-token-xyz")
        .expect("store token");
    assert_eq!(
        store.get_oauth_token().expect("read").as_deref(),
        Some("dummy-token-xyz")
    );
    let dbg = format!("{store:?}");
    assert!(!dbg.contains("dummy-token-xyz"));
    assert!(store.delete_oauth_token().expect("delete"));
    assert_eq!(store.get_oauth_token().expect("after delete"), None);
}

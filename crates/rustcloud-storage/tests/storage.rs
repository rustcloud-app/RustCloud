//! Integration tests for SQLite metadata, LRU disk cache, and secret stores.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustcloud_core::TrackId;
use rustcloud_storage::{
    ArtistRecord, CacheEntryRecord, CacheKind, DEFAULT_CACHE_LIMIT_BYTES, Database, DiskCache,
    EvictionReport, HistoryEntry, LoudnessMeta, MemorySecretStore, OfflineDownload, OfflineStatus,
    PlaylistRecord, SCHEMA_VERSION, SecretStore, StorageError, TrackRecord, cache_file_name,
};
use serde_json::json;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustcloud-storage-test-{label}-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sample_track(id: u64, title: &str, updated_at: i64) -> TrackRecord {
    TrackRecord {
        id: TrackId(id),
        title: title.to_owned(),
        artist: "mono.dept".to_owned(),
        artist_id: None,
        genre: Some("Ambient".to_owned()),
        duration_sec: 224,
        artwork_url: Some(format!("https://img.example/{id}.jpg")),
        permalink_url: Some(format!("https://soundcloud.example/{id}")),
        stream_url: Some(format!("https://stream.example/{id}")),
        waveform_url: Some(format!("https://wave.example/{id}.json")),
        play_count: 51_000,
        like_count: 1_900,
        downloadable: true,
        updated_at,
    }
}

fn assert_no_tmp_files(dir: &Path) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.ends_with(".tmp"),
            "leftover temp file in {}: {name}",
            dir.display()
        );
    }
}

#[test]
fn opens_file_in_wal_mode_and_creates_all_tables() {
    let temp = TempDir::new("schema");
    let db_path = temp.path().join("nested").join("rustcloud.db");
    let db = Database::open(&db_path).expect("open database");

    assert_eq!(db.schema_version().expect("schema version"), SCHEMA_VERSION);
    assert_eq!(
        db.journal_mode()
            .expect("journal mode")
            .to_ascii_lowercase(),
        "wal"
    );
    drop(db);

    let conn = rusqlite::Connection::open(&db_path).expect("reopen raw connection");
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .expect("prepare table query");
    let mut tables: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .expect("query tables")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("collect tables");
    tables.sort();
    assert_eq!(
        tables,
        vec![
            "artists",
            "cache_entries",
            "history",
            "likes_cache",
            "loudness_meta",
            "lyrics_cache",
            "offline_downloads",
            "playlist_tracks",
            "playlists",
            "settings",
            "tracks",
        ]
    );
}

#[test]
fn rejects_future_schema_versions() {
    let temp = TempDir::new("future-schema");
    let db_path = temp.path().join("future.db");
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw db");
        conn.execute_batch("PRAGMA user_version = 99;")
            .expect("set version");
    }
    match Database::open(&db_path) {
        Err(StorageError::UnsupportedSchema(99)) => {}
        other => panic!("expected UnsupportedSchema(99), got {other:?}"),
    }
}

#[test]
fn track_artist_search_and_reopen_persistence() {
    let temp = TempDir::new("tracks");
    let db_path = temp.path().join("meta.db");
    {
        let db = Database::open(&db_path).expect("open database");
        let mut artist = ArtistRecord::new(77, "mono.dept");
        artist.followers_count = 12_345;
        artist.permalink_url = Some("https://soundcloud.example/mono".to_owned());
        db.upsert_artist(&artist).expect("upsert artist");

        let mut track = sample_track(1001, "Concrete Rain 03", 500);
        track.artist_id = Some(77);
        db.upsert_track(&track).expect("upsert track");
        let mut second = sample_track(1002, "100% Pure_Ambient", 600);
        second.artist = "other".to_owned();
        db.upsert_track(&second).expect("upsert second track");

        assert_eq!(db.get_artist(77).expect("get artist"), Some(artist));
        assert_eq!(db.get_track(TrackId(1001)).expect("get track"), Some(track));
        let listed = db.list_tracks(10).expect("list tracks");
        assert_eq!(
            listed.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![TrackId(1002), TrackId(1001)]
        );

        let found = db.search_tracks("concrete", 10).expect("search title");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, TrackId(1001));
        let escaped = db.search_tracks("100%", 10).expect("search percent");
        assert_eq!(escaped.len(), 1);
        assert_eq!(escaped[0].id, TrackId(1002));
        let underscore = db.search_tracks("_Ambient", 10).expect("search underscore");
        assert_eq!(underscore.len(), 1);
        assert_eq!(underscore[0].id, TrackId(1002));
        assert!(
            db.search_tracks("missing", 10)
                .expect("search missing")
                .is_empty()
        );
    }

    {
        let db = Database::open(&db_path).expect("reopen database");
        assert_eq!(db.schema_version().expect("schema version"), SCHEMA_VERSION);
        let track = db.get_track(TrackId(1001)).expect("get persisted track");
        assert_eq!(track.expect("track exists").title, "Concrete Rain 03");
    }
}

#[test]
fn deleting_artist_nulls_track_reference_and_deleting_track_updates_playlists() {
    let db = Database::open_in_memory().expect("open memory db");
    let artist = ArtistRecord::new(5, "soren");
    db.upsert_artist(&artist).expect("upsert artist");
    let mut track = sample_track(2001, "Amber Tape Loop", 10);
    track.artist_id = Some(5);
    db.upsert_track(&track).expect("upsert track");
    db.upsert_track(&sample_track(2002, "Second", 11))
        .expect("upsert second");

    assert!(db.delete_artist(5).expect("delete artist"));
    assert!(!db.delete_artist(5).expect("delete missing artist"));
    assert!(db.get_artist(5).expect("get deleted artist").is_none());
    let orphan = db
        .get_track(TrackId(2001))
        .expect("get track")
        .expect("track remains");
    assert_eq!(orphan.artist, "mono.dept");
    assert_eq!(orphan.artist_id, None);

    let playlist = PlaylistRecord::new(10, "Archive");
    db.upsert_playlist(&playlist).expect("upsert playlist");
    db.add_playlist_track(10, TrackId(2001), 0)
        .expect("add first");
    db.add_playlist_track(10, TrackId(2002), 1)
        .expect("add second");
    assert!(db.delete_track(TrackId(2001)).expect("delete track"));
    assert!(
        !db.delete_track(TrackId(2001))
            .expect("delete missing track")
    );
    assert!(db.get_track(TrackId(2001)).expect("get deleted").is_none());
    assert_eq!(
        db.playlist_tracks(10)
            .expect("playlist tracks")
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![TrackId(2002)]
    );
    assert_eq!(
        db.get_playlist(10)
            .expect("get playlist")
            .expect("exists")
            .track_count,
        1
    );
}

#[test]
fn playlist_tracks_keep_order_counts_and_cascade() {
    let temp = TempDir::new("playlists");
    let db_path = temp.path().join("meta.db");
    {
        let mut db = Database::open(&db_path).expect("open database");
        for (id, title) in [(301, "First"), (302, "Second"), (303, "Third")] {
            db.upsert_track(&sample_track(id, title, id as i64))
                .expect("upsert track");
        }
        let playlist = PlaylistRecord::new(9, "Late night coding");
        db.upsert_playlist(&playlist).expect("upsert playlist");

        db.add_playlist_track(9, TrackId(301), 5).expect("add 301");
        db.add_playlist_track(9, TrackId(302), 1).expect("add 302");
        assert_eq!(
            db.playlist_tracks(9)
                .expect("playlist tracks")
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            vec![TrackId(302), TrackId(301)]
        );
        assert_eq!(
            db.get_playlist(9)
                .expect("get playlist")
                .expect("exists")
                .track_count,
            2
        );

        assert!(
            db.remove_playlist_track(9, TrackId(301))
                .expect("remove 301")
        );
        assert!(
            !db.remove_playlist_track(9, TrackId(301))
                .expect("remove missing")
        );
        assert_eq!(
            db.get_playlist(9)
                .expect("get playlist")
                .expect("exists")
                .track_count,
            1
        );

        db.replace_playlist_tracks(9, &[TrackId(303), TrackId(301), TrackId(302)])
            .expect("replace tracks");
        assert_eq!(
            db.playlist_tracks(9)
                .expect("playlist tracks")
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            vec![TrackId(303), TrackId(301), TrackId(302)]
        );
        assert_eq!(
            db.get_playlist(9)
                .expect("get playlist")
                .expect("exists")
                .track_count,
            3
        );
        assert_eq!(db.list_playlists().expect("list playlists").len(), 1);
    }

    {
        let db = Database::open(&db_path).expect("reopen database");
        assert!(db.delete_playlist(9).expect("delete playlist"));
        assert!(db.get_playlist(9).expect("get playlist").is_none());
        assert!(db.playlist_tracks(9).expect("playlist tracks").is_empty());
        assert!(db.search_tracks("First", 10).expect("track remains").len() == 1);
    }
}

#[test]
fn history_returns_newest_first_and_clears() {
    let db = Database::open_in_memory().expect("open memory db");
    db.record_play(TrackId(1), 100, 1_000).expect("play 1");
    db.record_play(TrackId(2), 300, 3_000).expect("play 2");
    db.record_play(TrackId(3), 200, 2_000).expect("play 3");
    let row_id = db.record_play_now(TrackId(4), 500).expect("play now");
    assert!(row_id > 0);

    let history: Vec<HistoryEntry> = db.history(10).expect("history");
    assert_eq!(history.len(), 4);
    assert_eq!(history[0].track_id, TrackId(4));
    let tail: Vec<(TrackId, i64, u32)> = history[1..]
        .iter()
        .map(|entry| (entry.track_id, entry.played_at, entry.ms_played))
        .collect();
    assert_eq!(
        tail,
        vec![
            (TrackId(2), 300, 3_000),
            (TrackId(3), 200, 2_000),
            (TrackId(1), 100, 1_000),
        ]
    );
    let limited = db.history(2).expect("limited history");
    assert_eq!(limited.len(), 2);
    assert_eq!(history[..2], limited);

    assert_eq!(db.clear_history().expect("clear history"), 4);
    assert!(db.history(10).expect("empty history").is_empty());
}

#[test]
fn likes_cache_tracks_state_and_liked_track_metadata() {
    let db = Database::open_in_memory().expect("open memory db");
    for (id, title) in [(401, "A"), (402, "B"), (403, "C")] {
        db.upsert_track(&sample_track(id, title, id as i64))
            .expect("upsert track");
    }
    db.set_liked(TrackId(401), true, 10).expect("like 401");
    db.set_liked(TrackId(402), true, 20).expect("like 402");
    db.set_liked(TrackId(403), true, 30).expect("like 403");
    db.set_liked(TrackId(403), false, 40).expect("unlike 403");

    assert!(db.is_liked(TrackId(401)).expect("is liked"));
    assert!(!db.is_liked(TrackId(403)).expect("is unliked"));
    assert!(!db.is_liked(TrackId(999)).expect("missing is unliked"));
    assert_eq!(
        db.liked_track_ids().expect("liked ids"),
        vec![TrackId(402), TrackId(401)]
    );
    assert_eq!(
        db.liked_tracks(10)
            .expect("liked tracks")
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![TrackId(402), TrackId(401)]
    );
    assert_eq!(
        db.liked_tracks(1)
            .expect("limited liked tracks")
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![TrackId(402)]
    );
}

#[test]
fn cache_index_rows_support_upsert_touch_listing_and_totals() {
    let db = Database::open_in_memory().expect("open memory db");
    let first = CacheEntryRecord {
        key: "audio:1".to_owned(),
        kind: CacheKind::Audio,
        size_bytes: 1_000,
        last_access: 10,
        path: "cache/abc".to_owned(),
    };
    let second = CacheEntryRecord {
        key: "cover:2".to_owned(),
        kind: CacheKind::Cover,
        size_bytes: 250,
        last_access: 20,
        path: "cache/def".to_owned(),
    };
    db.upsert_cache_entry(&first).expect("insert first");
    db.upsert_cache_entry(&second).expect("insert second");
    assert_eq!(
        db.get_cache_entry("audio:1").expect("get first"),
        Some(first.clone())
    );
    assert_eq!(db.cache_total_bytes().expect("total"), 1_250);

    let mut updated = first.clone();
    updated.size_bytes = 1_500;
    updated.last_access = 30;
    db.upsert_cache_entry(&updated).expect("update first");
    assert_eq!(db.cache_total_bytes().expect("total after update"), 1_750);
    let listed = db.list_cache_entries().expect("list cache entries");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].key, "cover:2");
    assert_eq!(listed[1].key, "audio:1");

    assert!(db.touch_cache_entry("cover:2", 40).expect("touch"));
    assert!(!db.touch_cache_entry("missing", 40).expect("touch missing"));
    let listed = db.list_cache_entries().expect("list after touch");
    assert_eq!(listed[0].key, "audio:1");
    assert_eq!(listed[1].key, "cover:2");

    let invalid = CacheEntryRecord {
        key: String::new(),
        ..first
    };
    assert!(matches!(
        db.upsert_cache_entry(&invalid),
        Err(StorageError::InvalidCacheKey(_))
    ));
    assert!(db.delete_cache_entry("audio:1").expect("delete entry"));
    assert!(
        !db.delete_cache_entry("audio:1")
            .expect("delete missing entry")
    );
    assert_eq!(db.cache_total_bytes().expect("total after delete"), 250);
}

#[test]
fn offline_downloads_track_progress_and_status_filters() {
    let db = Database::open_in_memory().expect("open memory db");
    let mut download = OfflineDownload::new(TrackId(501));
    download.playlist_id = Some(42);
    db.upsert_offline_download(&download)
        .expect("queue download");
    assert!(
        db.update_offline_progress(TrackId(501), 128, 1_024, 999)
            .expect("progress")
    );
    assert!(
        !db.update_offline_progress(TrackId(999), 1, 2, 1)
            .expect("progress missing")
    );

    let stored = db
        .get_offline_download(TrackId(501))
        .expect("get download")
        .expect("download exists");
    assert_eq!(stored.status, OfflineStatus::Queued);
    assert_eq!(stored.bytes_done, 128);
    assert_eq!(stored.bytes_total, 1_024);
    assert_eq!(stored.updated_at, 999);

    let mut completed = stored.clone();
    completed.status = OfflineStatus::Completed;
    completed.file_path = Some("offline/abc".to_owned());
    completed.updated_at = 1_000;
    db.upsert_offline_download(&completed)
        .expect("complete download");
    let mut queued = OfflineDownload::new(TrackId(502));
    queued.updated_at = 1500;
    db.upsert_offline_download(&queued).expect("queue second");

    assert_eq!(
        db.list_offline_downloads().expect("list downloads").len(),
        2
    );
    let done = db
        .offline_downloads_by_status(OfflineStatus::Completed)
        .expect("completed downloads");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].track_id, TrackId(501));
    assert_eq!(
        db.get_offline_download(TrackId(501))
            .expect("get completed"),
        Some(completed)
    );
    assert!(
        db.delete_offline_download(TrackId(501))
            .expect("delete download")
    );
    assert!(
        !db.delete_offline_download(TrackId(501))
            .expect("delete missing")
    );
}

#[test]
fn loudness_metadata_and_settings_roundtrip() {
    let db = Database::open_in_memory().expect("open memory db");
    let mut meta = LoudnessMeta::new(TrackId(601), -14.25, -1.1);
    meta.sample_rate = 48_000;
    db.upsert_loudness(&meta).expect("upsert loudness");
    let loaded = db
        .get_loudness(TrackId(601))
        .expect("get loudness")
        .expect("exists");
    assert_eq!(loaded.sample_rate, 48_000);
    assert!((loaded.integrated_lufs + 14.25).abs() < 1e-4);
    assert!((loaded.true_peak + 1.1).abs() < 1e-4);
    assert!(db.delete_loudness(TrackId(601)).expect("delete loudness"));
    assert!(!db.delete_loudness(TrackId(601)).expect("delete missing"));

    let value = json!({"theme": "soundcloud-dark", "normalize": true, "gain": 2.5});
    db.set_setting("audio", &value).expect("set json setting");
    let loaded: serde_json::Value = db
        .get_setting("audio")
        .expect("get json setting")
        .expect("setting exists");
    assert_eq!(loaded, value);
    assert_eq!(
        db.get_setting_raw("audio").expect("raw setting"),
        Some(value.to_string())
    );

    db.set_setting_raw("raw-key", "raw value").expect("set raw");
    assert_eq!(
        db.get_setting_raw("raw-key").expect("get raw"),
        Some("raw value".to_owned())
    );
    assert!(
        db.get_setting::<String>("missing")
            .expect("missing setting")
            .is_none()
    );
    assert!(db.delete_setting("raw-key").expect("delete setting"));
    assert!(
        !db.delete_setting("raw-key")
            .expect("delete missing setting")
    );
}

#[test]
fn disk_cache_roundtrip_persists_index_and_leaves_no_temp_files() {
    let temp = TempDir::new("cache-roundtrip");
    assert_eq!(DEFAULT_CACHE_LIMIT_BYTES, 2 * 1024 * 1024 * 1024);
    let name = cache_file_name("audio:track:1");
    assert_eq!(name.len(), 32);
    assert_ne!(name, cache_file_name("audio:track:2"));

    {
        let cache = DiskCache::with_default_limit(temp.path()).expect("open cache");
        assert_eq!(
            cache.max_bytes().expect("max bytes"),
            DEFAULT_CACHE_LIMIT_BYTES
        );
        cache
            .put("audio:track:1", CacheKind::Audio, b"hello audio")
            .expect("put audio");
        cache
            .put("cover:track:1", CacheKind::Cover, b"jpeg-bytes")
            .expect("put cover");
        assert_eq!(cache.len().expect("len"), 2);
        assert!(!cache.is_empty().expect("is_empty"));
        assert!(cache.contains("audio:track:1").expect("contains"));
        assert_eq!(
            cache.get("audio:track:1").expect("get audio"),
            Some(b"hello audio".to_vec())
        );
        let info = cache
            .entry("audio:track:1")
            .expect("entry")
            .expect("entry exists");
        assert_eq!(info.kind, CacheKind::Audio);
        assert_eq!(info.size_bytes, 11);
        let entries = cache.entries().expect("entries");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].key, "audio:track:1");
        assert_eq!(cache.total_bytes().expect("total bytes"), 21);
        assert_no_tmp_files(cache.cache_dir());
    }

    {
        let cache = DiskCache::new(temp.path(), 1_000).expect("reopen cache");
        assert_eq!(cache.len().expect("len after reopen"), 2);
        assert_eq!(
            cache.get("cover:track:1").expect("get cover after reopen"),
            Some(b"jpeg-bytes".to_vec())
        );
        assert!(cache.remove("audio:track:1").expect("remove audio"));
        assert!(!cache.remove("audio:track:1").expect("remove missing"));
        assert_eq!(cache.get("audio:track:1").expect("get removed"), None);
        assert_eq!(cache.len().expect("len after remove"), 1);
        assert_no_tmp_files(cache.cache_dir());
    }
}

#[test]
fn disk_cache_evicts_least_recently_used_and_respects_updated_limit() {
    let temp = TempDir::new("cache-lru");
    let cache = DiskCache::new(temp.path(), 10).expect("open cache");
    cache.put("a", CacheKind::Audio, b"aaaa").expect("put a");
    cache.put("b", CacheKind::Audio, b"bbbb").expect("put b");
    assert_eq!(cache.get("a").expect("touch a"), Some(b"aaaa".to_vec()));
    cache.put("c", CacheKind::Audio, b"cccc").expect("put c");

    assert_eq!(cache.len().expect("len"), 2);
    assert!(cache.contains("a").expect("contains a"));
    assert!(!cache.contains("b").expect("b evicted"));
    assert!(cache.contains("c").expect("contains c"));
    assert_eq!(cache.total_bytes().expect("total"), 8);
    assert_eq!(cache.get("b").expect("get evicted b"), None);

    let report = cache.set_max_bytes(4).expect("shrink limit");
    assert_eq!(
        report,
        EvictionReport {
            entries_removed: 1,
            bytes_freed: 4,
        }
    );
    assert_eq!(cache.len().expect("len after shrink"), 1);
    assert!(cache.contains("c").expect("most recent kept"));

    let clear_report = cache.clear().expect("clear");
    assert_eq!(clear_report.entries_removed, 1);
    assert_eq!(clear_report.bytes_freed, 4);
    assert!(cache.is_empty().expect("empty after clear"));
    assert_eq!(cache.total_bytes().expect("total after clear"), 0);
    assert_no_tmp_files(cache.cache_dir());
}

#[test]
fn disk_cache_rejects_oversized_and_invalid_items() {
    let temp = TempDir::new("cache-limits");
    let cache = DiskCache::new(temp.path(), 4).expect("open cache");
    match cache.put("big", CacheKind::Audio, b"12345") {
        Err(StorageError::CacheEntryTooLarge { size: 5, limit: 4 }) => {}
        other => panic!("expected CacheEntryTooLarge, got {other:?}"),
    }
    assert!(cache.is_empty().expect("empty after rejection"));
    assert_eq!(cache.get("big").expect("rejected item not readable"), None);
    assert!(matches!(
        cache.put("", CacheKind::Audio, b"x"),
        Err(StorageError::InvalidCacheKey(_))
    ));
    assert!(matches!(
        cache.get(""),
        Err(StorageError::InvalidCacheKey(_))
    ));
    assert!(matches!(
        cache
            .put("too-large-for-zero", CacheKind::Other, b"x")
            .and_then(|_| cache.set_max_bytes(0))
            .and_then(|_| cache.put("z", CacheKind::Other, b"x")),
        Err(StorageError::CacheEntryTooLarge { .. })
    ));
}

#[test]
fn disk_cache_offline_files_are_separate_and_never_evicted() {
    let temp = TempDir::new("cache-offline");
    let cache = DiskCache::new(temp.path(), 4).expect("open cache");
    cache
        .put_offline("offline:track:700", b"full offline track payload")
        .expect("put offline");
    assert!(
        cache
            .contains_offline("offline:track:700")
            .expect("contains offline")
    );
    assert_eq!(
        cache.offline_total_bytes().expect("offline bytes"),
        b"full offline track payload".len() as u64
    );

    cache.put("a", CacheKind::Audio, b"aaaa").expect("put a");
    cache.put("b", CacheKind::Audio, b"bbbb").expect("put b");
    cache.put("c", CacheKind::Audio, b"cccc").expect("put c");
    let report = cache.evict().expect("evict");
    assert_eq!(report.entries_removed, 0);
    cache.clear().expect("clear cache");
    assert!(cache.is_empty().expect("cache empty"));

    assert_eq!(
        cache.get_offline("offline:track:700").expect("get offline"),
        Some(b"full offline track payload".to_vec())
    );
    assert_ne!(cache.cache_dir(), cache.offline_dir());
    assert_no_tmp_files(cache.cache_dir());
    assert_no_tmp_files(cache.offline_dir());

    assert!(
        cache
            .remove_offline("offline:track:700")
            .expect("remove offline")
    );
    assert!(
        !cache
            .remove_offline("offline:track:700")
            .expect("remove missing offline")
    );
    assert_eq!(cache.offline_total_bytes().expect("offline bytes empty"), 0);
    assert_eq!(
        cache
            .get_offline("offline:track:700")
            .expect("get removed offline"),
        None
    );
}

#[test]
fn disk_cache_handles_missing_and_corrupt_index_entries() {
    let temp = TempDir::new("cache-corrupt");
    {
        let cache = DiskCache::new(temp.path(), 100).expect("open cache");
        cache
            .put("keep", CacheKind::Audio, b"payload")
            .expect("put keep");
        cache
            .put("gone", CacheKind::Audio, b"payload")
            .expect("put gone");
        fs::remove_file(cache.cache_dir().join(cache_file_name("gone")))
            .expect("delete backing file");
    }
    {
        let cache = DiskCache::new(temp.path(), 100).expect("reopen cache");
        assert!(cache.contains("keep").expect("contains keep"));
        assert!(!cache.contains("gone").expect("missing file pruned on load"));
        assert_eq!(cache.get("gone").expect("get gone"), None);
    }

    let bad_temp = TempDir::new("cache-bad-index");
    fs::create_dir_all(bad_temp.path().join("cache")).expect("create cache dir");
    fs::write(
        bad_temp.path().join("cache").join("index.json"),
        b"{not json",
    )
    .expect("write corrupt index");
    match DiskCache::new(bad_temp.path(), 100) {
        Err(StorageError::CorruptCacheIndex(_)) => {}
        other => panic!("expected CorruptCacheIndex, got {other:?}"),
    }
}

#[test]
fn memory_secret_store_stores_oauth_token_without_leaking_it_in_debug() {
    let store = MemorySecretStore::new();
    assert_eq!(store.get_oauth_token().expect("empty token"), None);
    store
        .set_oauth_token("super-secret-token")
        .expect("store token");
    assert_eq!(
        store.get_oauth_token().expect("read token"),
        Some("super-secret-token".to_owned())
    );
    assert_eq!(
        store.get_secret("oauth_token").expect("read by account"),
        Some("super-secret-token".to_owned())
    );
    let debug = format!("{store:?}");
    assert!(!debug.contains("super-secret-token"));
    assert!(!debug.contains("oauth_token"));
    assert!(debug.contains("entries"));

    assert!(store.delete_oauth_token().expect("delete token"));
    assert!(!store.delete_oauth_token().expect("delete missing token"));
    assert_eq!(store.get_oauth_token().expect("after delete"), None);

    assert!(matches!(
        store.set_oauth_token(""),
        Err(StorageError::InvalidSecret(_))
    ));
    assert!(matches!(
        store.get_secret(""),
        Err(StorageError::InvalidSecret(_))
    ));
}

#[test]
fn upsert_track_auto_creates_missing_artist_and_preserves_cover_url() {
    let temp = TempDir::new("fk-coalesce");
    let db = Database::open(temp.path().join("db.sqlite")).expect("open db");

    let mut full = TrackRecord::new(TrackId(991_001), "FK Safe Track", "New Artist");
    full.artist_id = Some(888_777);
    full.artwork_url = Some("https://i1.sndcdn.com/artworks-test-t300x300.jpg".to_owned());
    full.stream_url = Some("https://api-v2.soundcloud.com/media/test".to_owned());
    full.play_count = 1234;
    db.upsert_track(&full).expect("upsert full track");

    // Partial update with NULL cover/stream/0 plays must NOT wipe persisted metadata.
    let mut partial = TrackRecord::new(TrackId(991_001), "FK Safe Track", "New Artist");
    partial.artist_id = Some(888_777);
    partial.artwork_url = None;
    partial.stream_url = None;
    partial.play_count = 0;
    db.upsert_track(&partial).expect("upsert partial track");

    let loaded = db
        .get_track(TrackId(991_001))
        .expect("get track")
        .expect("track exists");
    assert_eq!(
        loaded.artwork_url.as_deref(),
        Some("https://i1.sndcdn.com/artworks-test-t300x300.jpg")
    );
    assert_eq!(
        loaded.stream_url.as_deref(),
        Some("https://api-v2.soundcloud.com/media/test")
    );
    assert_eq!(loaded.play_count, 1234);
}

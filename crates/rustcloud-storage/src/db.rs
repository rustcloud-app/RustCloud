//! SQLite metadata store running in WAL mode.
//!
//! The store is intentionally synchronous: the application must only call it from a
//! background worker, never from the UI thread.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use rustcloud_core::TrackId;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{Result, StorageError};
use crate::models::{
    ArtistRecord, CacheEntryRecord, CacheKind, HistoryEntry, LoudnessMeta, OfflineDownload,
    OfflineStatus, PlaylistRecord, TrackRecord, now_unix_secs,
};

/// Current SQLite schema version.
pub const SCHEMA_VERSION: i64 = 2;

const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS lyrics_cache (
    track_id INTEGER PRIMARY KEY,
    source TEXT NOT NULL,
    synced INTEGER NOT NULL DEFAULT 1,
    raw_lrc TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

const SCHEMA_V1: &str = r#"
CREATE TABLE artists (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL,
    permalink_url TEXT,
    avatar_url TEXT,
    followers_count INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

CREATE TABLE tracks (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    artist TEXT NOT NULL DEFAULT '',
    artist_id INTEGER REFERENCES artists(id) ON DELETE SET NULL,
    genre TEXT,
    duration_sec INTEGER NOT NULL DEFAULT 0,
    artwork_url TEXT,
    permalink_url TEXT,
    stream_url TEXT,
    waveform_url TEXT,
    play_count INTEGER NOT NULL DEFAULT 0,
    like_count INTEGER NOT NULL DEFAULT 0,
    downloadable INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_tracks_artist_id ON tracks(artist_id);
CREATE INDEX idx_tracks_updated_at ON tracks(updated_at DESC);

CREATE TABLE playlists (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    user_id INTEGER,
    artwork_url TEXT,
    track_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);
CREATE INDEX idx_playlist_tracks_order ON playlist_tracks(playlist_id, position);

CREATE TABLE history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id INTEGER NOT NULL,
    played_at INTEGER NOT NULL,
    ms_played INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_history_played_at ON history(played_at DESC, id DESC);

CREATE TABLE likes_cache (
    track_id INTEGER PRIMARY KEY,
    liked INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_likes_cache_updated_at ON likes_cache(updated_at DESC);

CREATE TABLE cache_entries (
    key TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    last_access INTEGER NOT NULL,
    path TEXT NOT NULL
);
CREATE INDEX idx_cache_entries_last_access ON cache_entries(last_access);

CREATE TABLE offline_downloads (
    track_id INTEGER PRIMARY KEY,
    playlist_id INTEGER,
    status TEXT NOT NULL,
    bytes_done INTEGER NOT NULL DEFAULT 0,
    bytes_total INTEGER NOT NULL DEFAULT 0,
    file_path TEXT,
    error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_offline_downloads_status ON offline_downloads(status);

CREATE TABLE loudness_meta (
    track_id INTEGER PRIMARY KEY,
    integrated_lufs REAL NOT NULL,
    true_peak REAL NOT NULL,
    sample_rate INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

const TRACK_COLUMNS: &str = "id, title, artist, artist_id, genre, duration_sec, artwork_url, \
    permalink_url, stream_url, waveform_url, play_count, like_count, downloadable, updated_at";

const ARTIST_COLUMNS: &str = "id, username, permalink_url, avatar_url, followers_count, updated_at";

const PLAYLIST_COLUMNS: &str =
    "id, title, user_id, artwork_url, track_count, created_at, updated_at";

const CACHE_ENTRY_COLUMNS: &str = "key, kind, size_bytes, last_access, path";

const OFFLINE_COLUMNS: &str = "track_id, playlist_id, status, bytes_done, bytes_total, \
    file_path, error, created_at, updated_at";

fn to_db_id(id: u64) -> Result<i64> {
    i64::try_from(id).map_err(|_| StorageError::InvalidId(id))
}

fn parse_cache_kind(value: &str) -> Result<CacheKind> {
    CacheKind::parse(value)
        .ok_or_else(|| StorageError::InvalidData(format!("unknown cache kind: {value}")))
}

fn parse_offline_status(value: &str) -> Result<OfflineStatus> {
    OfflineStatus::parse(value)
        .ok_or_else(|| StorageError::InvalidData(format!("unknown offline status: {value}")))
}

fn map_track(row: &Row<'_>) -> rusqlite::Result<TrackRecord> {
    Ok(TrackRecord {
        id: TrackId(row.get::<_, i64>(0)? as u64),
        title: row.get(1)?,
        artist: row.get(2)?,
        artist_id: row.get::<_, Option<i64>>(3)?.map(|v| v as u64),
        genre: row.get(4)?,
        duration_sec: row.get::<_, i64>(5)?.max(0) as u32,
        artwork_url: row.get(6)?,
        permalink_url: row.get(7)?,
        stream_url: row.get(8)?,
        waveform_url: row.get(9)?,
        play_count: row.get::<_, i64>(10)?.max(0) as u64,
        like_count: row.get::<_, i64>(11)?.max(0) as u64,
        downloadable: row.get::<_, i64>(12)? != 0,
        updated_at: row.get(13)?,
    })
}

fn map_artist(row: &Row<'_>) -> rusqlite::Result<ArtistRecord> {
    Ok(ArtistRecord {
        id: row.get::<_, i64>(0)? as u64,
        username: row.get(1)?,
        permalink_url: row.get(2)?,
        avatar_url: row.get(3)?,
        followers_count: row.get::<_, i64>(4)?.max(0) as u64,
        updated_at: row.get(5)?,
    })
}

fn map_playlist(row: &Row<'_>) -> rusqlite::Result<PlaylistRecord> {
    Ok(PlaylistRecord {
        id: row.get::<_, i64>(0)? as u64,
        title: row.get(1)?,
        user_id: row.get::<_, Option<i64>>(2)?.map(|v| v as u64),
        artwork_url: row.get(3)?,
        track_count: row.get::<_, i64>(4)?.max(0) as u32,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn map_cache_entry(row: &Row<'_>) -> rusqlite::Result<(CacheEntryRecord, String)> {
    let kind_raw: String = row.get(1)?;
    Ok((
        CacheEntryRecord {
            key: row.get(0)?,
            kind: CacheKind::parse(&kind_raw).unwrap_or(CacheKind::Other),
            size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
            last_access: row.get(3)?,
            path: row.get(4)?,
        },
        kind_raw,
    ))
}

fn map_offline(row: &Row<'_>) -> rusqlite::Result<(OfflineDownload, String)> {
    let status_raw: String = row.get(2)?;
    Ok((
        OfflineDownload {
            track_id: TrackId(row.get::<_, i64>(0)? as u64),
            playlist_id: row.get::<_, Option<i64>>(1)?.map(|v| v as u64),
            status: OfflineStatus::parse(&status_raw).unwrap_or(OfflineStatus::Failed),
            bytes_done: row.get::<_, i64>(3)?.max(0) as u64,
            bytes_total: row.get::<_, i64>(4)?.max(0) as u64,
            file_path: row.get(5)?,
            error: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        },
        status_raw,
    ))
}

fn escape_like(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

fn ensure_valid_cache_entry(entry: &CacheEntryRecord) -> Result<()> {
    if entry.key.is_empty() {
        return Err(StorageError::InvalidCacheKey(
            "cache key must not be empty".to_owned(),
        ));
    }
    Ok(())
}

/// SQLite metadata store with WAL journaling and idempotent migrations.
pub struct Database {
    conn: Connection,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("schema_version", &self.schema_version().ok())
            .finish_non_exhaustive()
    }
}

impl Database {
    /// Opens (and creates if needed) a database file, enabling WAL mode.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    /// Opens an ephemeral in-memory database, useful for tests and headless runs.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn)
    }

    fn from_connection(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(5_000))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        // `PRAGMA journal_mode` returns the resulting mode as a row.
        let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Returns the current `PRAGMA user_version` schema version.
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    /// Returns the active SQLite journal mode (for example `"wal"`).
    pub fn journal_mode(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))?)
    }

    // ------------------------------------------------------------------
    // Artists
    // ------------------------------------------------------------------

    /// Inserts or replaces an artist profile.
    pub fn upsert_artist(&self, artist: &ArtistRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO artists (id, username, permalink_url, avatar_url, followers_count, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                username = excluded.username,
                permalink_url = excluded.permalink_url,
                avatar_url = excluded.avatar_url,
                followers_count = excluded.followers_count,
                updated_at = excluded.updated_at",
            params![
                to_db_id(artist.id)?,
                artist.username,
                artist.permalink_url,
                artist.avatar_url,
                to_db_id(artist.followers_count)?,
                artist.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Fetches an artist profile by its SoundCloud user id.
    pub fn get_artist(&self, id: u64) -> Result<Option<ArtistRecord>> {
        let sql = format!("SELECT {ARTIST_COLUMNS} FROM artists WHERE id = ?1");
        Ok(self
            .conn
            .query_row(&sql, params![to_db_id(id)?], map_artist)
            .optional()?)
    }

    /// Deletes an artist profile; tracks keep their display name and lose `artist_id`.
    pub fn delete_artist(&self, id: u64) -> Result<bool> {
        let affected = self
            .conn
            .execute("DELETE FROM artists WHERE id = ?1", params![to_db_id(id)?])?;
        Ok(affected > 0)
    }

    // ------------------------------------------------------------------
    // Tracks
    // ------------------------------------------------------------------

    /// Inserts or updates track metadata.
    pub fn upsert_track(&self, track: &TrackRecord) -> Result<()> {
        if let Some(aid) = track.artist_id {
            // Ensure parent row exists so tracks.artist_id foreign key never drops covers/streams.
            self.conn.execute(
                "INSERT OR IGNORE INTO artists (id, username, updated_at) VALUES (?1, ?2, ?3)",
                params![to_db_id(aid)?, track.artist, track.updated_at],
            )?;
        }
        self.conn.execute(
            "INSERT INTO tracks (id, title, artist, artist_id, genre, duration_sec, artwork_url,
                                 permalink_url, stream_url, waveform_url, play_count, like_count,
                                 downloadable, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                artist_id = COALESCE(excluded.artist_id, tracks.artist_id),
                genre = COALESCE(excluded.genre, tracks.genre),
                duration_sec = MAX(excluded.duration_sec, tracks.duration_sec),
                artwork_url = COALESCE(excluded.artwork_url, tracks.artwork_url),
                permalink_url = COALESCE(excluded.permalink_url, tracks.permalink_url),
                stream_url = COALESCE(excluded.stream_url, tracks.stream_url),
                waveform_url = COALESCE(excluded.waveform_url, tracks.waveform_url),
                play_count = MAX(excluded.play_count, tracks.play_count),
                like_count = MAX(excluded.like_count, tracks.like_count),
                downloadable = MAX(excluded.downloadable, tracks.downloadable),
                updated_at = excluded.updated_at",
            params![
                to_db_id(track.id.0)?,
                track.title,
                track.artist,
                track.artist_id.map(to_db_id).transpose()?,
                track.genre,
                i64::from(track.duration_sec),
                track.artwork_url,
                track.permalink_url,
                track.stream_url,
                track.waveform_url,
                to_db_id(track.play_count)?,
                to_db_id(track.like_count)?,
                i64::from(track.downloadable),
                track.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Fetches a track by id.
    pub fn get_track(&self, id: TrackId) -> Result<Option<TrackRecord>> {
        let sql = format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE id = ?1");
        Ok(self
            .conn
            .query_row(&sql, params![to_db_id(id.0)?], map_track)
            .optional()?)
    }

    /// Lists tracks most recently updated first.
    pub fn list_tracks(&self, limit: u32) -> Result<Vec<TrackRecord>> {
        let sql =
            format!("SELECT {TRACK_COLUMNS} FROM tracks ORDER BY updated_at DESC, id ASC LIMIT ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![i64::from(limit)], map_track)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Searches track titles and artist names using a case-insensitive substring match.
    pub fn search_tracks(&self, query: &str, limit: u32) -> Result<Vec<TrackRecord>> {
        let sql = format!(
            "SELECT {TRACK_COLUMNS} FROM tracks
             WHERE title LIKE ?1 ESCAPE '\\' OR artist LIKE ?1 ESCAPE '\\'
             ORDER BY updated_at DESC, id ASC LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let pattern = escape_like(query);
        let rows = stmt.query_map(params![pattern, i64::from(limit)], map_track)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Deletes a track, cascading playlist membership and refreshing playlist counts.
    pub fn delete_track(&self, id: TrackId) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let affected = tx.execute("DELETE FROM tracks WHERE id = ?1", params![to_db_id(id.0)?])?;
        if affected > 0 {
            tx.execute(
                "UPDATE playlists
                 SET track_count = (
                     SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = playlists.id
                 )
                 WHERE track_count != (
                     SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = playlists.id
                 )",
                [],
            )?;
        }
        tx.commit()?;
        Ok(affected > 0)
    }

    // ------------------------------------------------------------------
    // Playlists
    // ------------------------------------------------------------------

    /// Inserts or updates a playlist record.
    pub fn upsert_playlist(&self, playlist: &PlaylistRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO playlists (id, title, user_id, artwork_url, track_count, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                user_id = excluded.user_id,
                artwork_url = excluded.artwork_url,
                track_count = excluded.track_count,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at",
            params![
                to_db_id(playlist.id)?,
                playlist.title,
                playlist.user_id.map(to_db_id).transpose()?,
                playlist.artwork_url,
                i64::from(playlist.track_count),
                playlist.created_at,
                playlist.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Fetches a playlist by id.
    pub fn get_playlist(&self, id: u64) -> Result<Option<PlaylistRecord>> {
        let sql = format!("SELECT {PLAYLIST_COLUMNS} FROM playlists WHERE id = ?1");
        Ok(self
            .conn
            .query_row(&sql, params![to_db_id(id)?], map_playlist)
            .optional()?)
    }

    /// Lists all playlists ordered by most recently updated.
    pub fn list_playlists(&self) -> Result<Vec<PlaylistRecord>> {
        let sql =
            format!("SELECT {PLAYLIST_COLUMNS} FROM playlists ORDER BY updated_at DESC, id ASC");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_playlist)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Deletes a playlist and, via cascade, its `playlist_tracks` rows.
    pub fn delete_playlist(&self, id: u64) -> Result<bool> {
        let affected = self.conn.execute(
            "DELETE FROM playlists WHERE id = ?1",
            params![to_db_id(id)?],
        )?;
        Ok(affected > 0)
    }

    /// Adds a track to a playlist at a given ordering position.
    pub fn add_playlist_track(
        &self,
        playlist_id: u64,
        track_id: TrackId,
        position: i64,
    ) -> Result<()> {
        let playlist_id = to_db_id(playlist_id)?;
        let track_id = to_db_id(track_id.0)?;
        self.conn.execute(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(playlist_id, track_id) DO UPDATE SET position = excluded.position",
            params![playlist_id, track_id, position],
        )?;
        self.refresh_playlist_count(playlist_id)?;
        Ok(())
    }

    /// Removes a track from a playlist.
    pub fn remove_playlist_track(&self, playlist_id: u64, track_id: TrackId) -> Result<bool> {
        let playlist_id = to_db_id(playlist_id)?;
        let affected = self.conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, to_db_id(track_id.0)?],
        )?;
        if affected > 0 {
            self.refresh_playlist_count(playlist_id)?;
        }
        Ok(affected > 0)
    }

    /// Replaces all tracks of a playlist atomically in the given order.
    pub fn replace_playlist_tracks(
        &mut self,
        playlist_id: u64,
        track_ids: &[TrackId],
    ) -> Result<()> {
        let playlist_id = to_db_id(playlist_id)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES (?1, ?2, ?3)",
            )?;
            for (index, track_id) in track_ids.iter().enumerate() {
                stmt.execute(params![
                    playlist_id,
                    to_db_id(track_id.0)?,
                    i64::try_from(index).map_err(|_| StorageError::InvalidId(index as u64))?
                ])?;
            }
        }
        tx.execute(
            "UPDATE playlists
             SET track_count = (SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1)
             WHERE id = ?1",
            params![playlist_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Returns the tracks of a playlist in stored order.
    pub fn playlist_tracks(&self, playlist_id: u64) -> Result<Vec<TrackRecord>> {
        let track_columns = TRACK_COLUMNS
            .split(", ")
            .map(|column| format!("t.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {track_columns} FROM playlist_tracks pt
             JOIN tracks t ON t.id = pt.track_id
             WHERE pt.playlist_id = ?1
             ORDER BY pt.position ASC, t.id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![to_db_id(playlist_id)?], map_track)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn refresh_playlist_count(&self, playlist_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists
             SET track_count = (SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1)
             WHERE id = ?1",
            params![playlist_id],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // History
    // ------------------------------------------------------------------

    /// Appends a playback event and returns its row id.
    pub fn record_play(&self, track_id: TrackId, played_at: i64, ms_played: u32) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO history (track_id, played_at, ms_played) VALUES (?1, ?2, ?3)",
            params![to_db_id(track_id.0)?, played_at, i64::from(ms_played)],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Records a playback event stamped with the current time.
    pub fn record_play_now(&self, track_id: TrackId, ms_played: u32) -> Result<i64> {
        self.record_play(track_id, now_unix_secs(), ms_played)
    }

    /// Returns the most recent playback events first.
    pub fn history(&self, limit: u32) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, track_id, played_at, ms_played FROM history
             ORDER BY played_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::from(limit)], |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                track_id: TrackId(row.get::<_, i64>(1)? as u64),
                played_at: row.get(2)?,
                ms_played: row.get::<_, i64>(3)?.max(0) as u32,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Clears the whole listening history and returns the number of removed rows.
    pub fn clear_history(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM history", [])?)
    }

    // ------------------------------------------------------------------
    // Likes cache
    // ------------------------------------------------------------------

    /// Stores the cached liked state for a track.
    pub fn set_liked(&self, track_id: TrackId, liked: bool, updated_at: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO likes_cache (track_id, liked, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(track_id) DO UPDATE SET
                liked = excluded.liked,
                updated_at = excluded.updated_at",
            params![to_db_id(track_id.0)?, i64::from(liked), updated_at],
        )?;
        Ok(())
    }

    /// Returns whether a track is marked as liked in the cache.
    pub fn is_liked(&self, track_id: TrackId) -> Result<bool> {
        let liked: Option<i64> = self
            .conn
            .query_row(
                "SELECT liked FROM likes_cache WHERE track_id = ?1",
                params![to_db_id(track_id.0)?],
                |row| row.get(0),
            )
            .optional()?;
        Ok(liked.unwrap_or(0) != 0)
    }

    /// Lists all liked track ids, most recently updated first.
    pub fn liked_track_ids(&self) -> Result<Vec<TrackId>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id FROM likes_cache WHERE liked = 1 ORDER BY updated_at DESC, track_id ASC",
        )?;
        let rows = stmt.query_map([], |row| Ok(TrackId(row.get::<_, i64>(0)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Lists liked tracks that are present in the metadata cache.
    pub fn liked_tracks(&self, limit: u32) -> Result<Vec<TrackRecord>> {
        let track_columns = TRACK_COLUMNS
            .split(", ")
            .map(|column| format!("t.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {track_columns} FROM likes_cache lc
             JOIN tracks t ON t.id = lc.track_id
             WHERE lc.liked = 1
             ORDER BY lc.updated_at DESC, t.id ASC LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![i64::from(limit)], map_track)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ------------------------------------------------------------------
    // Disk cache index mirror
    // ------------------------------------------------------------------

    /// Inserts or updates a cache index row.
    pub fn upsert_cache_entry(&self, entry: &CacheEntryRecord) -> Result<()> {
        ensure_valid_cache_entry(entry)?;
        self.conn.execute(
            "INSERT INTO cache_entries (key, kind, size_bytes, last_access, path)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(key) DO UPDATE SET
                kind = excluded.kind,
                size_bytes = excluded.size_bytes,
                last_access = excluded.last_access,
                path = excluded.path",
            params![
                entry.key,
                entry.kind.as_str(),
                to_db_id(entry.size_bytes)?,
                entry.last_access,
                entry.path,
            ],
        )?;
        Ok(())
    }

    /// Fetches a cache index row by key.
    pub fn get_cache_entry(&self, key: &str) -> Result<Option<CacheEntryRecord>> {
        let sql = format!("SELECT {CACHE_ENTRY_COLUMNS} FROM cache_entries WHERE key = ?1");
        let raw = self
            .conn
            .query_row(&sql, params![key], map_cache_entry)
            .optional()?;
        match raw {
            Some((entry, kind_raw)) => {
                parse_cache_kind(&kind_raw)?;
                Ok(Some(entry))
            }
            None => Ok(None),
        }
    }

    /// Updates the last-access timestamp of a cache row.
    pub fn touch_cache_entry(&self, key: &str, last_access: i64) -> Result<bool> {
        let affected = self.conn.execute(
            "UPDATE cache_entries SET last_access = ?2 WHERE key = ?1",
            params![key, last_access],
        )?;
        Ok(affected > 0)
    }

    /// Removes a cache index row.
    pub fn delete_cache_entry(&self, key: &str) -> Result<bool> {
        let affected = self
            .conn
            .execute("DELETE FROM cache_entries WHERE key = ?1", params![key])?;
        Ok(affected > 0)
    }

    /// Lists cache index rows from least to most recently accessed.
    pub fn list_cache_entries(&self) -> Result<Vec<CacheEntryRecord>> {
        let sql = format!(
            "SELECT {CACHE_ENTRY_COLUMNS} FROM cache_entries ORDER BY last_access ASC, key ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_cache_entry)?;
        let mut out = Vec::new();
        for row in rows {
            let (entry, kind_raw) = row?;
            parse_cache_kind(&kind_raw)?;
            out.push(entry);
        }
        Ok(out)
    }

    /// Sums the recorded sizes of all cache index rows.
    pub fn cache_total_bytes(&self) -> Result<u64> {
        let total: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM cache_entries",
            [],
            |row| row.get(0),
        )?;
        Ok(total.max(0) as u64)
    }

    // ------------------------------------------------------------------
    // Offline downloads
    // ------------------------------------------------------------------

    /// Inserts or updates an offline download entry.
    pub fn upsert_offline_download(&self, download: &OfflineDownload) -> Result<()> {
        self.conn.execute(
            "INSERT INTO offline_downloads (track_id, playlist_id, status, bytes_done, bytes_total,
                                            file_path, error, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(track_id) DO UPDATE SET
                playlist_id = excluded.playlist_id,
                status = excluded.status,
                bytes_done = excluded.bytes_done,
                bytes_total = excluded.bytes_total,
                file_path = excluded.file_path,
                error = excluded.error,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at",
            params![
                to_db_id(download.track_id.0)?,
                download.playlist_id.map(to_db_id).transpose()?,
                download.status.as_str(),
                to_db_id(download.bytes_done)?,
                to_db_id(download.bytes_total)?,
                download.file_path,
                download.error,
                download.created_at,
                download.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Fetches an offline download by track id.
    pub fn get_offline_download(&self, track_id: TrackId) -> Result<Option<OfflineDownload>> {
        let sql = format!("SELECT {OFFLINE_COLUMNS} FROM offline_downloads WHERE track_id = ?1");
        let raw = self
            .conn
            .query_row(&sql, params![to_db_id(track_id.0)?], map_offline)
            .optional()?;
        match raw {
            Some((download, status_raw)) => {
                parse_offline_status(&status_raw)?;
                Ok(Some(download))
            }
            None => Ok(None),
        }
    }

    /// Lists all offline downloads ordered by most recently updated.
    pub fn list_offline_downloads(&self) -> Result<Vec<OfflineDownload>> {
        let sql = format!(
            "SELECT {OFFLINE_COLUMNS} FROM offline_downloads ORDER BY updated_at DESC, track_id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_offline)?;
        let mut out = Vec::new();
        for row in rows {
            let (download, status_raw) = row?;
            parse_offline_status(&status_raw)?;
            out.push(download);
        }
        Ok(out)
    }

    /// Lists offline downloads filtered by lifecycle status.
    pub fn offline_downloads_by_status(
        &self,
        status: OfflineStatus,
    ) -> Result<Vec<OfflineDownload>> {
        let sql = format!(
            "SELECT {OFFLINE_COLUMNS} FROM offline_downloads
             WHERE status = ?1 ORDER BY updated_at DESC, track_id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![status.as_str()], map_offline)?;
        let mut out = Vec::new();
        for row in rows {
            let (download, status_raw) = row?;
            parse_offline_status(&status_raw)?;
            out.push(download);
        }
        Ok(out)
    }

    /// Updates the transfer progress of an existing offline download.
    pub fn update_offline_progress(
        &self,
        track_id: TrackId,
        bytes_done: u64,
        bytes_total: u64,
        updated_at: i64,
    ) -> Result<bool> {
        let affected = self.conn.execute(
            "UPDATE offline_downloads
             SET bytes_done = ?2, bytes_total = ?3, updated_at = ?4
             WHERE track_id = ?1",
            params![
                to_db_id(track_id.0)?,
                to_db_id(bytes_done)?,
                to_db_id(bytes_total)?,
                updated_at
            ],
        )?;
        Ok(affected > 0)
    }

    /// Removes an offline download entry.
    pub fn delete_offline_download(&self, track_id: TrackId) -> Result<bool> {
        let affected = self.conn.execute(
            "DELETE FROM offline_downloads WHERE track_id = ?1",
            params![to_db_id(track_id.0)?],
        )?;
        Ok(affected > 0)
    }

    // ------------------------------------------------------------------
    // Loudness metadata
    // ------------------------------------------------------------------

    /// Caches loudness analysis for a track.
    pub fn upsert_loudness(&self, meta: &LoudnessMeta) -> Result<()> {
        self.conn.execute(
            "INSERT INTO loudness_meta (track_id, integrated_lufs, true_peak, sample_rate, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(track_id) DO UPDATE SET
                integrated_lufs = excluded.integrated_lufs,
                true_peak = excluded.true_peak,
                sample_rate = excluded.sample_rate,
                updated_at = excluded.updated_at",
            params![
                to_db_id(meta.track_id.0)?,
                f64::from(meta.integrated_lufs),
                f64::from(meta.true_peak),
                i64::from(meta.sample_rate),
                meta.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Fetches cached loudness analysis for a track.
    pub fn get_loudness(&self, track_id: TrackId) -> Result<Option<LoudnessMeta>> {
        let raw: Option<(i64, f64, f64, i64, i64)> = self
            .conn
            .query_row(
                "SELECT track_id, integrated_lufs, true_peak, sample_rate, updated_at
                 FROM loudness_meta WHERE track_id = ?1",
                params![to_db_id(track_id.0)?],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(raw.map(
            |(_track_id, integrated_lufs, true_peak, sample_rate, updated_at)| LoudnessMeta {
                track_id,
                integrated_lufs: integrated_lufs as f32,
                true_peak: true_peak as f32,
                sample_rate: sample_rate.max(0) as u32,
                updated_at,
            },
        ))
    }

    /// Deletes cached loudness analysis for a track.
    pub fn delete_loudness(&self, track_id: TrackId) -> Result<bool> {
        let affected = self.conn.execute(
            "DELETE FROM loudness_meta WHERE track_id = ?1",
            params![to_db_id(track_id.0)?],
        )?;
        Ok(affected > 0)
    }

    // ------------------------------------------------------------------
    // Settings
    // ------------------------------------------------------------------

    /// Stores a JSON-serialized value under `key`.
    pub fn set_setting<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        let raw = serde_json::to_string(value)?;
        self.set_setting_raw(key, &raw)
    }

    /// Stores a raw string value under `key`.
    pub fn set_setting_raw(&self, key: &str, value: &str) -> Result<()> {
        if key.eq_ignore_ascii_case(crate::secrets::OAUTH_TOKEN_ACCOUNT) {
            return Err(StorageError::ForbiddenSecretKey(key.to_owned()));
        }
        self.conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at",
            params![key, value, now_unix_secs()],
        )?;
        Ok(())
    }

    /// Loads and deserializes a JSON value stored under `key`.
    pub fn get_setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.get_setting_raw(key)? {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    /// Loads a raw string value stored under `key`.
    pub fn get_setting_raw(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Deletes a setting.
    pub fn delete_setting(&self, key: &str) -> Result<bool> {
        let affected = self
            .conn
            .execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(affected > 0)
    }

    /// Reads cached lyrics for a track. Returns `(source, synced, raw_lrc)`.
    pub fn get_lyrics(&self, track_id: TrackId) -> Result<Option<(String, bool, String)>> {
        let id = to_db_id(track_id.0)?;
        let row = self
            .conn
            .query_row(
                "SELECT source, synced, raw_lrc FROM lyrics_cache WHERE track_id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Saves or replaces cached lyrics for a track.
    pub fn put_lyrics(
        &self,
        track_id: TrackId,
        source: &str,
        synced: bool,
        raw_lrc: &str,
    ) -> Result<()> {
        let id = to_db_id(track_id.0)?;
        let now = now_unix_secs();
        self.conn.execute(
            "INSERT INTO lyrics_cache (track_id, source, synced, raw_lrc, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(track_id) DO UPDATE SET
               source = excluded.source,
               synced = excluded.synced,
               raw_lrc = excluded.raw_lrc,
               updated_at = excluded.updated_at",
            params![id, source, i64::from(synced), raw_lrc, now],
        )?;
        Ok(())
    }

    /// Deletes cached lyrics for a track.
    pub fn delete_lyrics(&self, track_id: TrackId) -> Result<bool> {
        let id = to_db_id(track_id.0)?;
        let affected = self
            .conn
            .execute("DELETE FROM lyrics_cache WHERE track_id = ?1", params![id])?;
        Ok(affected > 0)
    }

    /// Removes all cached lyrics rows.
    pub fn clear_lyrics_cache(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM lyrics_cache", [])?)
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchema(version));
    }
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.transaction()?;
    if version < 1 {
        tx.execute_batch(SCHEMA_V1)?;
    }
    if version < 2 {
        tx.execute_batch(SCHEMA_V2)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_cache_roundtrip_and_delete() {
        let db = Database::open_in_memory().unwrap();
        let tid = TrackId(42);
        assert_eq!(db.get_lyrics(tid).unwrap(), None);
        db.put_lyrics(tid, "lrclib", true, "[00:01.00] Hello")
            .unwrap();
        let got = db.get_lyrics(tid).unwrap().unwrap();
        assert_eq!(
            got,
            ("lrclib".to_owned(), true, "[00:01.00] Hello".to_owned())
        );
        db.put_lyrics(tid, "whisper", true, "[00:02.00] World")
            .unwrap();
        assert_eq!(db.get_lyrics(tid).unwrap().unwrap().0, "whisper");
        assert!(db.delete_lyrics(tid).unwrap());
        assert_eq!(db.get_lyrics(tid).unwrap(), None);
    }
}

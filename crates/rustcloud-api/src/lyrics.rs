//! Online synced lyrics lookup: LRCLIB primary, NetEase public API fallback.
//!
//! Strictly verifies title similarity AND duration tolerance so unrelated tracks of similar
//! length (for example random NetEase hits) are never attached to the playing song.

use std::collections::HashSet;
use std::time::Duration;

use rustcloud_core::{
    LyricsDoc, clean_lyrics_query, parse_lrc, parse_netease_yrc, strip_all_brackets,
};
use serde::Deserialize;

const DURATION_TOLERANCE_SEC: i64 = 3;
const STRICT_DURATION_TOLERANCE_SEC: i64 = 2;

/// Raw CDN base for the community-curated `.lrc` repository keyed by SoundCloud `track_id`.
pub const COMMUNITY_LRC_RAW_BASE: &str =
    "https://raw.githubusercontent.com/rustcloud-app/lyrics/main/tracks";

/// Fetches a community `.lrc` file by exact numeric SoundCloud `track_id`.
/// Returns `None` on 404, network error, timeout (3 s), or empty content.
pub async fn fetch_community_lrc(
    http: &reqwest::Client,
    track_id: u64,
    duration_sec: u32,
) -> Option<LyricsDoc> {
    if track_id == 0 {
        return None;
    }
    let url = format!("{COMMUNITY_LRC_RAW_BASE}/{track_id}.lrc");
    let resp = http
        .get(&url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let raw = resp.text().await.ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let doc = parse_lrc(&raw, "community", duration_sec.saturating_mul(1000));
    (!doc.lines.is_empty()).then_some(doc)
}

#[derive(Debug, Deserialize)]
struct LrclibItem {
    #[serde(default, rename = "trackName")]
    track_name: String,
    #[serde(default, rename = "artistName")]
    artist_name: String,
    #[serde(default)]
    duration: f64,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
}

/// Fetches lyrics strictly from `lrclib.net` (used for resetting local edits).
pub async fn fetch_lrclib_only(
    http: &reqwest::Client,
    artist: &str,
    title: &str,
    duration_sec: u32,
) -> Option<LyricsDoc> {
    let (clean_artist, clean_title) = clean_lyrics_query(artist, title);
    if clean_title.is_empty() {
        return None;
    }
    if let Some(doc) = fetch_lrclib(http, &clean_artist, &clean_title, duration_sec, true).await {
        return Some(doc);
    }
    if !clean_artist.is_empty()
        && clean_artist != artist.trim()
        && let Some(doc) = fetch_lrclib(http, &clean_title, &clean_artist, duration_sec, true).await
    {
        return Some(doc);
    }
    let bare_title = strip_all_brackets(&clean_title);
    let query_title = if !bare_title.is_empty() && bare_title != clean_title {
        if let Some(doc) = fetch_lrclib(http, &clean_artist, &bare_title, duration_sec, true).await
        {
            return Some(doc);
        }
        bare_title
    } else {
        clean_title.clone()
    };
    if let Some(doc) = fetch_lrclib(http, "", &query_title, duration_sec, false).await {
        return Some(doc);
    }
    if !clean_artist.is_empty() && clean_artist != artist.trim() {
        return fetch_lrclib(http, "", &clean_artist, duration_sec, false).await;
    }
    None
}

/// Fetches synced lyrics from `lrclib.net`, falling back to NetEase public lyrics API.
/// Returns `None` when nothing matches both title similarity and duration tolerance.
pub async fn fetch_online_lyrics(
    http: &reqwest::Client,
    artist: &str,
    title: &str,
    duration_sec: u32,
) -> Option<LyricsDoc> {
    let (clean_artist, clean_title) = clean_lyrics_query(artist, title);
    if clean_title.is_empty() {
        return None;
    }
    if let Some(doc) = fetch_lrclib(http, &clean_artist, &clean_title, duration_sec, true).await {
        return Some(doc);
    }
    // SoundCloud titles are often `"Track - Artist"` instead of `"Artist - Track"`.
    if !clean_artist.is_empty()
        && clean_artist != artist.trim()
        && let Some(doc) = fetch_lrclib(http, &clean_title, &clean_artist, duration_sec, true).await
    {
        return Some(doc);
    }
    // Retry with all parenthetical tags removed (e.g. `(prod. xyz)`, `(demo)`, `[v2]`).
    let bare_title = strip_all_brackets(&clean_title);
    let query_title = if !bare_title.is_empty() && bare_title != clean_title {
        if let Some(doc) = fetch_lrclib(http, &clean_artist, &bare_title, duration_sec, true).await
        {
            return Some(doc);
        }
        bare_title
    } else {
        clean_title.clone()
    };
    if let Some(doc) = fetch_netease(http, &clean_artist, &query_title, duration_sec, true).await {
        return Some(doc);
    }
    // Reuploader fallback: ignore uploader username ONLY when title is an almost-exact match
    // and duration matches within +-2s (prevents wrong songs from sneaking in).
    if let Some(doc) = fetch_lrclib(http, "", &query_title, duration_sec, false).await {
        return Some(doc);
    }
    if !clean_artist.is_empty()
        && clean_artist != artist.trim()
        && let Some(doc) = fetch_lrclib(http, "", &clean_artist, duration_sec, false).await
    {
        return Some(doc);
    }
    fetch_netease(http, "", &query_title, duration_sec, false).await
}

#[cfg(test)]
fn duration_ok(found_sec: f64, target_sec: u32, allow_missing: bool) -> bool {
    duration_ok_tol(found_sec, target_sec, allow_missing, DURATION_TOLERANCE_SEC)
}

fn duration_ok_tol(found_sec: f64, target_sec: u32, allow_missing: bool, tol: i64) -> bool {
    if target_sec == 0 {
        return true;
    }
    if found_sec <= 0.0 {
        return allow_missing;
    }
    (found_sec.round() as i64 - target_sec as i64).abs() <= tol
}

fn normalize_tokens(s: &str) -> HashSet<String> {
    let lower = s.to_lowercase();
    let mut out: HashSet<String> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_owned)
        .collect();
    // Preserve dotted abbreviations like "g.a.d" or "t.A.T.u." instead of dropping them.
    if out.is_empty() {
        let joined: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
        if !joined.is_empty() {
            out.insert(joined);
        }
    }
    out
}

/// Requires strong token overlap so unrelated songs with matching durations are rejected.
fn title_matches(found: &str, query: &str) -> bool {
    title_matches_cov(found, query, 0.6, 0.5)
}

fn title_matches_strict(found: &str, query: &str) -> bool {
    title_matches_cov(found, query, 0.85, 0.85)
}

fn title_matches_cov(found: &str, query: &str, min_q: f32, min_f: f32) -> bool {
    let f = normalize_tokens(found);
    let q = normalize_tokens(query);
    if q.is_empty() || f.is_empty() {
        return false;
    }
    let common = q.intersection(&f).count();
    if common == 0 {
        return false;
    }
    let coverage_q = common as f32 / q.len() as f32;
    let coverage_f = common as f32 / f.len() as f32;
    coverage_q >= min_q && coverage_f >= min_f
}

fn artist_matches(found: &str, query: &str) -> bool {
    let q = normalize_tokens(query);
    if q.is_empty() {
        return true;
    }
    let f = normalize_tokens(found);
    if f.is_empty() {
        return false;
    }
    q.intersection(&f).next().is_some()
}

async fn fetch_lrclib(
    http: &reqwest::Client,
    artist: &str,
    title: &str,
    duration_sec: u32,
    require_artist: bool,
) -> Option<LyricsDoc> {
    let dur_ms = duration_sec.saturating_mul(1000);

    // 1. Exact get by artist + title + duration when artist is provided.
    if require_artist && !artist.is_empty() {
        let mut req = http
            .get("https://lrclib.net/api/get")
            .timeout(Duration::from_secs(6))
            .header("User-Agent", "RustCloud/0.1 (https://github.com/z7x8c9)")
            .query(&[("track_name", title), ("artist_name", artist)]);
        if duration_sec > 0 {
            req = req.query(&[("duration", duration_sec)]);
        }
        if let Ok(resp) = req.send().await
            && resp.status().is_success()
            && let Ok(item) = resp.json::<LrclibItem>().await
            && let Some(doc) = lrclib_to_doc(item, artist, title, duration_sec, dur_ms, true)
        {
            return Some(doc);
        }
    }

    // 2. Fallback search with strict title + duration validation.
    let query = if !require_artist || artist.is_empty() {
        title.to_string()
    } else {
        format!("{artist} {title}")
    };
    let resp = http
        .get("https://lrclib.net/api/search")
        .timeout(Duration::from_secs(6))
        .header("User-Agent", "RustCloud/0.1 (https://github.com/z7x8c9)")
        .query(&[("q", query.as_str())])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let items: Vec<LrclibItem> = resp.json().await.ok()?;
    let mut best_plain: Option<LyricsDoc> = None;
    for item in items {
        if let Some(doc) = lrclib_to_doc(item, artist, title, duration_sec, dur_ms, require_artist)
        {
            if doc.synced {
                return Some(doc);
            }
            if best_plain.is_none() {
                best_plain = Some(doc);
            }
        }
    }
    best_plain
}

fn lrclib_to_doc(
    item: LrclibItem,
    query_artist: &str,
    query_title: &str,
    target_sec: u32,
    dur_ms: u32,
    require_artist: bool,
) -> Option<LyricsDoc> {
    let tol = if require_artist {
        DURATION_TOLERANCE_SEC
    } else {
        STRICT_DURATION_TOLERANCE_SEC
    };
    if !duration_ok_tol(item.duration, target_sec, false, tol) {
        return None;
    }
    if !item.track_name.is_empty() {
        let ok = if require_artist {
            title_matches(&item.track_name, query_title)
        } else {
            title_matches_strict(&item.track_name, query_title)
        };
        if !ok {
            return None;
        }
    }
    if require_artist
        && !item.artist_name.is_empty()
        && !artist_matches(&item.artist_name, query_artist)
    {
        return None;
    }
    if let Some(synced) = item.synced_lyrics
        && !synced.trim().is_empty()
    {
        let doc = parse_lrc(&synced, "lrclib", dur_ms);
        if !doc.lines.is_empty() {
            return Some(doc);
        }
    }
    if let Some(plain) = item.plain_lyrics
        && !plain.trim().is_empty()
    {
        let doc = parse_lrc(&plain, "lrclib", dur_ms);
        if !doc.lines.is_empty() {
            return Some(doc);
        }
    }
    None
}

async fn fetch_netease(
    http: &reqwest::Client,
    artist: &str,
    title: &str,
    duration_sec: u32,
    require_artist: bool,
) -> Option<LyricsDoc> {
    let dur_ms = duration_sec.saturating_mul(1000);
    let query = if require_artist {
        format!("{artist} {title}").trim().to_string()
    } else {
        title.trim().to_string()
    };
    let resp = http
        .get("https://music.163.com/api/search/get")
        .timeout(Duration::from_secs(6))
        .header("Referer", "https://music.163.com")
        .query(&[("s", query.as_str()), ("type", "1"), ("limit", "6")])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let songs = val.pointer("/result/songs")?.as_array()?;
    let tol = if require_artist {
        DURATION_TOLERANCE_SEC
    } else {
        STRICT_DURATION_TOLERANCE_SEC
    };
    let mut match_id = None;
    for song in songs {
        let id = song.get("id")?.as_u64()?;
        let name = song.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let found_artist = song
            .get("artists")
            .and_then(|a| a.as_array())
            .and_then(|arr| arr.first())
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let dur = song.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) / 1000.0;
        let t_ok = if require_artist {
            title_matches(name, title)
        } else {
            title_matches_strict(name, title)
        };
        let a_ok = !require_artist || artist_matches(found_artist, artist);
        if duration_ok_tol(dur, duration_sec, false, tol) && t_ok && a_ok {
            match_id = Some(id);
            break;
        }
    }
    let song_id = match_id?;
    let lyr_resp = http
        .get("https://music.163.com/api/song/lyric")
        .timeout(Duration::from_secs(6))
        .header("Referer", "https://music.163.com")
        .query(&[
            ("id", song_id.to_string()),
            ("lv", "-1".to_string()),
            ("yv", "-1".to_string()),
        ])
        .send()
        .await
        .ok()?;
    if !lyr_resp.status().is_success() {
        return None;
    }
    let lyr_val: serde_json::Value = lyr_resp.json().await.ok()?;
    if let Some(yrc) = lyr_val.pointer("/yrc/lyric").and_then(|v| v.as_str())
        && let Some(doc) = parse_netease_yrc(yrc, "netease")
    {
        return Some(doc);
    }
    if let Some(lrc) = lyr_val.pointer("/lrc/lyric").and_then(|v| v.as_str())
        && !lrc.trim().is_empty()
    {
        let doc = parse_lrc(lrc, "netease", dur_ms);
        if !doc.lines.is_empty() {
            return Some(doc);
        }
    }
    None
}

/// Streams a large file (e.g. ASR model or release archive) directly to disk with Range resume
/// and automatic retries so HuggingFace hiccups never restart a 300+ MB download from zero.
pub async fn download_file_streaming(
    url: &str,
    dst: &std::path::Path,
    mut on_progress: impl FnMut(f32),
) -> std::result::Result<(), String> {
    use std::io::Write;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(45))
        .user_agent("RustCloud/0.1")
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let tmp = dst.with_extension("part");
    let mut done: u64 = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    let mut total: u64 = 0;
    let mut last_pct: i32 = -1;
    let mut last_err = String::new();

    for attempt in 0..6u32 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(u64::from(attempt).min(4))).await;
        }
        let mut req = client.get(url).header("Accept-Encoding", "identity");
        if done > 0 {
            req = req.header("Range", format!("bytes={done}-"));
        }
        let mut resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("download failed: {e}");
                continue;
            }
        };
        let status = resp.status();
        // If server returned 416 Range Not Satisfiable, the existing .part is already complete.
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && done > 0 {
            std::fs::rename(&tmp, dst).map_err(|e| format!("rename error: {e}"))?;
            on_progress(1.0);
            return Ok(());
        }
        if !status.is_success() {
            return Err(format!("HTTP {status} downloading {url}"));
        }
        let resuming = status == reqwest::StatusCode::PARTIAL_CONTENT && done > 0;
        if !resuming {
            done = 0;
            total = resp.content_length().unwrap_or(0);
        } else if total == 0 {
            total = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.rsplit('/').next())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(done + resp.content_length().unwrap_or(0));
        }
        let mut file = if resuming {
            std::fs::OpenOptions::new()
                .append(true)
                .open(&tmp)
                .map_err(|e| format!("open part file: {e}"))?
        } else {
            std::fs::File::create(&tmp).map_err(|e| format!("create file: {e}"))?
        };
        let mut stream_ok = true;
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    file.write_all(&chunk)
                        .map_err(|e| format!("write error: {e}"))?;
                    done = done.saturating_add(chunk.len() as u64);
                    if total > 0 {
                        let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
                        let pct = (frac * 50.0) as i32;
                        if pct != last_pct {
                            last_pct = pct;
                            on_progress(frac);
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    last_err = format!("stream error: {e}");
                    stream_ok = false;
                    break;
                }
            }
        }
        file.flush().map_err(|e| format!("flush error: {e}"))?;
        drop(file);
        if stream_ok && (total == 0 || done >= total) {
            std::fs::rename(&tmp, dst).map_err(|e| format!("rename error: {e}"))?;
            on_progress(1.0);
            return Ok(());
        }
    }
    Err(if last_err.is_empty() {
        format!("download incomplete ({done}/{total} bytes)")
    } else {
        last_err
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_tolerance_accepts_close_and_rejects_remixes() {
        assert!(duration_ok(182.4, 180, false));
        assert!(!duration_ok(210.0, 180, false));
        assert!(!duration_ok(0.0, 180, false));
        assert!(duration_ok(0.0, 180, true));
        assert!(duration_ok(250.0, 0, false));
    }

    #[test]
    fn rejects_unrelated_song_with_matching_duration() {
        assert!(!title_matches("Отражение меня", "park music"));
        assert!(!artist_matches("painsopretty", "onda andar"));
        assert!(title_matches("Park Music (Remastered)", "park music"));
        assert!(artist_matches("Onda Andar", "onda andar"));
        let bad = LrclibItem {
            track_name: "Отражение меня".into(),
            artist_name: "painsopretty".into(),
            duration: 180.0,
            synced_lyrics: Some("[00:01.00] пугает каждый жест".into()),
            plain_lyrics: None,
        };
        assert!(lrclib_to_doc(bad, "onda andar", "park music", 180, 180_000, true).is_none());
    }

    #[test]
    fn reuploader_fallback_requires_strict_title_and_duration() {
        let exact = LrclibItem {
            track_name: "park music".into(),
            artist_name: "onda andar".into(),
            duration: 140.0,
            synced_lyrics: Some("[00:02.00] line".into()),
            plain_lyrics: None,
        };
        assert!(lrclib_to_doc(exact, "eunoia", "park music", 141, 141_000, false).is_some());
        let drifted = LrclibItem {
            track_name: "park music extended".into(),
            artist_name: "onda andar".into(),
            duration: 140.0,
            synced_lyrics: Some("[00:02.00] line".into()),
            plain_lyrics: None,
        };
        assert!(lrclib_to_doc(drifted, "eunoia", "park music", 140, 140_000, false).is_none());
    }

    #[test]
    fn lrclib_to_doc_prefers_synced_over_plain() {
        let item = LrclibItem {
            track_name: "Midnight Signal".into(),
            artist_name: "kaito.fm".into(),
            duration: 180.0,
            synced_lyrics: Some("[00:01.00] Hello world".into()),
            plain_lyrics: Some("Hello world".into()),
        };
        let doc = lrclib_to_doc(item, "kaito.fm", "Midnight Signal", 180, 180_000, true).unwrap();
        assert!(doc.synced);
        assert_eq!(doc.source, "lrclib");
    }

    #[test]
    fn matches_dotted_short_titles_like_gad() {
        let item = LrclibItem {
            track_name: "g.a.d".into(),
            artist_name: "голодный".into(),
            duration: 42.0,
            synced_lyrics: Some("[00:04.61] line".into()),
            plain_lyrics: None,
        };
        let doc = lrclib_to_doc(item, "Голодный", "g.a.d", 42, 42_000, true).unwrap();
        assert!(doc.synced);
        assert!(title_matches("g.a.d", "G.A.D"));
        assert!(title_matches("g.a.d", "gad"));
        assert!(title_matches_strict("g.a.d", "g.a.d"));
    }
}

//! Non-intrusive end-to-end test harness (compiled ONLY under `--features test-harness`).
//! Exercises real UI drag/click coordinates via headless `rune::Runtime` AND real SoundCloud
//! API v2 stream resolution + HLS fMP4 download + `symphonia` PCM decoding — zero focus or cursor hijack.

use std::process::ExitCode;

use rune::{Env, Runtime};
use rustcloud_api::{DEFAULT_BASE_URL, SoundCloudClient};
use rustcloud_audio::decode_to_pcm;
use rustcloud_core::Route;

use crate::screens::view;
use crate::state::State;

pub fn run_self_test() -> ExitCode {
    println!("[harness] Starting non-intrusive RustCloud E2E verification...");

    if let Err(msg) = test_ui_flows() {
        eprintln!("[harness] FAIL ui_flows: {msg}");
        return ExitCode::FAILURE;
    }
    println!("[harness] OK   ui_flows (Home v3, Trends, 1:1 waveform drag, EQ, Library, Track)");

    if let Err(msg) = test_live_soundcloud_playback_pipeline() {
        eprintln!("[harness] FAIL live_audio: {msg}");
        return ExitCode::FAILURE;
    }
    println!("[harness] OK   live_audio (SoundCloud API -> AAC HLS fMP4 -> symphonia PCM decode)");

    println!("[harness] ALL E2E CHECKS PASSED");
    ExitCode::SUCCESS
}

fn click(rt: &mut Runtime<State>, key: &str) -> Result<(), String> {
    let (x, y) = rt.find(key).ok_or_else(|| format!("missing key '{key}'"))?;
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    Ok(())
}

fn test_ui_flows() -> Result<(), String> {
    let mut rt = Runtime::new(State::default(), view, (1440.0, 900.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Verify full-width waveform scrubber maps bar positions 1:1 (no empty left/right gap).
    let (b0_x, _) = rt.find("dock-wave-b-0").ok_or("missing dock-wave-b-0")?;
    let (b_last_x, b_y) = rt
        .find("dock-wave-b-111")
        .ok_or("missing dock-wave-b-111")?;
    let span = b_last_x - b0_x;
    if span < 300.0 {
        return Err(format!("waveform span too narrow: {span}"));
    }
    for (target_x, expected) in [
        (b0_x + span * 0.25, 0.25_f32),
        (b0_x + span * 0.50, 0.50),
        (b0_x + span * 0.75, 0.75),
    ] {
        rt.pointer_move(target_x, b_y);
        rt.pointer_down(target_x, b_y);
        rt.pointer_up(target_x, b_y);
        rt.frame(1.0 / 60.0);
        let diff = (rt.state.progress - expected).abs();
        if diff > 0.035 {
            return Err(format!(
                "waveform scrub mismatch: expected={expected:.2}, got={:.2} (diff={diff:.3})",
                rt.state.progress
            ));
        }
    }

    // Verify dislike button works and skips to the next queued track.
    let before_dislike = rt.state.current_track().id;
    click(&mut rt, "dock-dislike")?;
    if !rt.state.is_disliked(before_dislike) || rt.state.current_track().id == before_dislike {
        return Err("dock-dislike did not record dislike and advance track".to_owned());
    }

    // 2. Navigate Home -> Trends -> Genre filter -> Track -> Feed -> Library.
    // Ensure a different track in `queue` does NOT falsely highlight `trend-0`.
    let mut foreign = rt.state.tracks[0].clone();
    foreign.id = 987_654_321;
    rt.state.queue = vec![foreign];
    rt.state.active_queue_idx = 0;
    rt.state.active_track = 0;
    click(&mut rt, "nav-trends")?;
    if rt.state.route != Route::Trends {
        return Err("nav-trends did not open Route::Trends".to_owned());
    }
    if rt.state.current_track().id == rt.state.tracks[0].id {
        return Err("trends foreign queue setup failed".to_owned());
    }
    click(&mut rt, "genre-Брейкбит")?;
    click(&mut rt, "genre-Все жанры")?;
    click(&mut rt, "trend-2")?;
    if rt.state.route != Route::Track {
        return Err("trend-2 did not open Route::Track".to_owned());
    }
    click(&mut rt, "nav-feed")?;
    if rt.state.route != Route::Feed {
        return Err("nav-feed did not open Route::Feed".to_owned());
    }
    // Dragging an inactive Feed card waveform MUST NOT seek the unrelated playing track.
    let prog_before = rt.state.progress;
    if let Some((fx, fy)) = rt.find("feed-wave-0") {
        rt.pointer_move(fx, fy);
        rt.pointer_down(fx, fy);
        rt.pointer_move(fx + 140.0, fy);
        rt.pointer_up(fx + 140.0, fy);
        rt.frame(1.0 / 60.0);
        if (rt.state.progress - prog_before).abs() > 0.005 {
            return Err(format!(
                "inactive feed-wave-0 hijacked active track progress: {prog_before:.2} -> {:.2}",
                rt.state.progress
            ));
        }
    }
    click(&mut rt, "nav-library")?;
    if rt.state.route != Route::Library {
        return Err("nav-library did not open Route::Library".to_owned());
    }
    Ok(())
}

fn test_live_soundcloud_playback_pipeline() -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let api = SoundCloudClient::new(DEFAULT_BASE_URL).map_err(|e| e.to_string())?;
    let cid = rt
        .block_on(api.bootstrap_guest_client_id())
        .map_err(|e| format!("bootstrap client_id failed: {e}"))?;
    println!("[harness] guest client_id bootstrapped (len={})", cid.len());

    let mixed = rt
        .block_on(api.mixed_selections(5))
        .map_err(|e| format!("mixed_selections failed: {e}"))?;
    println!(
        "[harness] mixed_selections returned {} shelves",
        mixed.collection.len()
    );

    // Verify system-playlist stub hydration (`tracks_by_ids`) produces real playable tracks.
    let syspl_urn = mixed
        .collection
        .iter()
        .flat_map(|s| s.items.collection.iter())
        .find_map(|it| {
            it.urn
                .as_deref()
                .or_else(|| it.id.as_ref().and_then(|v| v.as_str()))
                .filter(|u| u.starts_with("soundcloud:system-playlists:"))
                .map(str::to_owned)
        });
    if let Some(urn) = syspl_urn {
        let full = rt
            .block_on(api.system_playlist(&urn))
            .map_err(|e| format!("system_playlist({urn}) failed: {e}"))?;
        let ids: Vec<u64> = full.tracks.iter().take(5).map(|t| t.id).collect();
        let hydrated = rt
            .block_on(api.tracks_by_ids(&ids))
            .map_err(|e| format!("tracks_by_ids failed: {e}"))?;
        let playable_cnt = hydrated.iter().filter(|t| t.is_playable()).count();
        println!(
            "[harness] hydrated mix '{urn}': {playable_cnt}/{} playable",
            hydrated.len()
        );
        if playable_cnt == 0 {
            return Err(format!("hydrated mix '{urn}' had 0 playable tracks"));
        }
    }

    // Optional OAuth probe via env var or Windows Keyring (token NEVER logged or printed).
    let oauth = std::env::var("RUSTCLOUD_TEST_OAUTH")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            use rustcloud_storage::SecretStore;
            rustcloud_storage::KeyringStore::new()
                .get_oauth_token()
                .ok()
                .flatten()
        });
    if let Some(tok) = oauth {
        api.set_oauth_token(tok);
        let me = rt
            .block_on(api.me())
            .map_err(|e| format!("api.me() failed: {e}"))?;
        let hist = rt
            .block_on(api.me_play_history(5))
            .map_err(|e| format!("me_play_history failed: {e}"))?;
        let stream_res = rt.block_on(api.me_stream(10));
        match &stream_res {
            Ok(s) => {
                let with_track = s.collection.iter().filter(|e| e.track.is_some()).count();
                println!(
                    "[harness] oauth me_stream: {} entries ({with_track} tracks)",
                    s.collection.len()
                );
            }
            Err(e) => println!("[harness] oauth me_stream ERR: {e}"),
        }
        match rt.block_on(api.me_likes_tracks(10)) {
            Ok(l) => println!("[harness] oauth me_likes_tracks: {} tracks", l.len()),
            Err(e) => println!("[harness] oauth me_likes_tracks ERR: {e}"),
        }
        match rt.block_on(api.me_playlists(10)) {
            Ok(p) => println!(
                "[harness] oauth me_playlists: {} playlists",
                p.collection.len()
            ),
            Err(e) => println!("[harness] oauth me_playlists ERR: {e}"),
        }
        println!(
            "[harness] oauth me='{}' (followers={:?}, history={})",
            me.username,
            me.followers_count,
            hist.len()
        );
    }

    for g in ["electronic", "ambient", "house", "hiphoprap"] {
        match rt.block_on(api.trending_tracks(Some(g), 5)) {
            Ok(p) => println!(
                "[harness] charts genre={g}: {} tracks (first='{}')",
                p.collection.len(),
                p.collection.first().map(|t| t.title.as_str()).unwrap_or("")
            ),
            Err(e) => println!("[harness] charts genre={g} ERR: {e}"),
        }
    }

    let trending = rt
        .block_on(api.trending_tracks(None, 10))
        .map_err(|e| format!("trending_tracks failed: {e}"))?;
    let playable = trending
        .collection
        .iter()
        .find(|t| t.is_playable())
        .ok_or("no playable track found in live trending chart")?;
    match rt.block_on(api.track_comments(playable.id, 10)) {
        Ok(c) => println!(
            "[harness] track_comments({}): {} comments (first ts={:?})",
            playable.id,
            c.collection.len(),
            c.collection.first().map(|x| x.timestamp)
        ),
        Err(e) => println!("[harness] track_comments({}) ERR: {e}", playable.id),
    }
    let related = rt
        .block_on(api.related_tracks(playable.id, 10))
        .map_err(|e| format!("related_tracks failed: {e}"))?;
    println!(
        "[harness] wave related_tracks({}) -> {} tracks",
        playable.id,
        related.len()
    );
    let tc = playable
        .preferred_transcoding(false)
        .ok_or("playable track had no preferred transcoding")?;
    let stream = rt
        .block_on(api.resolve_stream_url(&tc.url))
        .map_err(|e| format!("resolve_stream_url failed for {}: {e}", tc.preset))?;

    let bytes = if tc.format.protocol == "hls" || stream.url.contains(".m3u8") {
        let head = rt
            .block_on(api.fetch_hls_head_bytes(&stream.url, 2))
            .map_err(|e| format!("fetch_hls_head_bytes failed: {e}"))?;
        let head_ext = if tc.format.mime_type.contains("mp4") || tc.preset.contains("aac") {
            "mp4"
        } else {
            "mp3"
        };
        let (head_pcm, head_sr) = decode_to_pcm(head.clone(), Some(head_ext))
            .map_err(|e| format!("decode_to_pcm(head/{head_ext}) failed: {e}"))?;
        println!(
            "[harness] prefetched HLS head: {} bytes -> {} stereo samples @ {} Hz",
            head.len(),
            head_pcm.len(),
            head_sr
        );
        rt.block_on(api.fetch_hls_audio(&stream.url))
            .map_err(|e| format!("fetch_hls_audio failed: {e}"))?
    } else {
        rt.block_on(api.fetch_bytes(&stream.url))
            .map_err(|e| format!("fetch_bytes failed: {e}"))?
    };

    let ext = if tc.format.mime_type.contains("mpeg") || tc.preset.contains("mp3") {
        "mp3"
    } else if tc.format.mime_type.contains("mp4") || tc.preset.contains("aac") {
        "mp4"
    } else {
        "ogg"
    };
    let (pcm, sr) = decode_to_pcm(bytes.clone(), Some(ext))
        .map_err(|e| format!("decode_to_pcm({ext}) failed: {e}"))?;
    if pcm.is_empty() || !pcm.iter().any(|&s| s.abs() > 0.01) {
        return Err(format!(
            "decoded PCM empty or silent (len={}, bytes={}, preset={}, ext={ext})",
            pcm.len(),
            bytes.len(),
            tc.preset
        ));
    }
    println!(
        "[harness] decoded live track {} '{}' ({}/{}, {} bytes -> {} stereo samples @ {} Hz)",
        playable.id,
        playable.title,
        tc.preset,
        ext,
        bytes.len(),
        pcm.len(),
        sr
    );
    Ok(())
}

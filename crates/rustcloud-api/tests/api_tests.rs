//! Offline unit tests for SoundCloud API v2 models, client_id parsing, and token redaction.

use rustcloud_api::{
    ApiCollection, ApiComment, ApiLikeEntry, ApiPlayHistoryItem, ApiPlaylist, ApiSelection,
    ApiStreamEntry, ApiStreamUrl, ApiTrack, ApiWaveform, DEFAULT_BASE_URL, SoundCloudClient,
    extract_asset_script_urls, extract_client_id_from_js, parse_m3u8_segments,
    parse_m3u8_variant_url, upgrade_artwork_url,
};

const TRACK_COLLECTION_FIXTURE: &str = r#"{
  "collection": [
    {
      "id": 101,
      "title": "Midnight Signal (Edit)",
      "duration": 258000,
      "genre": "Electronic",
      "playback_count": 142000,
      "likes_count": 4800,
      "comment_count": 3,
      "waveform_url": "https://wave.sndcdn.com/abc.json",
      "user": { "id": 7, "username": "kaito.fm" },
      "media": {
        "transcodings": [
          {
            "url": "https://api-v2.soundcloud.com/media/1/stream/mp3",
            "preset": "mp3_0_1",
            "duration": 258000,
            "snipped": false,
            "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
          },
          {
            "url": "https://api-v2.soundcloud.com/media/1/stream/opus",
            "preset": "opus_0_0",
            "duration": 258000,
            "snipped": false,
            "format": { "protocol": "hls", "mime_type": "audio/ogg; codecs=\"opus\"" }
          }
        ]
      }
    }
  ],
  "next_href": "https://api-v2.soundcloud.com/search/tracks?offset=10"
}"#;

#[test]
fn parses_track_collection_and_selects_preferred_codec() {
    let page: ApiCollection<ApiTrack> =
        serde_json::from_str(TRACK_COLLECTION_FIXTURE).expect("valid track fixture");
    assert_eq!(page.collection.len(), 1);
    let tr = &page.collection[0];
    assert_eq!(tr.id, 101);
    assert_eq!(tr.user.username, "kaito.fm");

    let opus = tr.preferred_transcoding(true).expect("opus transcoding");
    assert!(opus.format.mime_type.contains("opus"));

    let mp3 = tr.preferred_transcoding(false).expect("mp3 transcoding");
    assert_eq!(mp3.format.protocol, "progressive");
}

#[test]
fn parses_comment_waveform_and_stream_url_fixtures() {
    let c: ApiComment = serde_json::from_str(
        r#"{"id":1,"body":"Sub hits!","timestamp":96000,"user":{"id":2,"username":"dima.rs"}}"#,
    )
    .expect("valid comment");
    assert_eq!(c.timestamp, 96_000);

    let wf: ApiWaveform =
        serde_json::from_str(r#"{"width":1800,"height":140,"samples":[10,45,120]}"#)
            .expect("valid waveform");
    assert_eq!(wf.samples.len(), 3);

    let su: ApiStreamUrl =
        serde_json::from_str(r#"{"url":"https://cf-media.sndcdn.com/stream.opus"}"#)
            .expect("valid stream url");
    assert!(su.url.starts_with("https://"));
}

#[test]
fn extracts_asset_urls_and_client_id() {
    let html = r#"<script src="https://a-v2.sndcdn.com/assets/50-abc123.js"></script><script src="https://a-v2.sndcdn.com/assets/51-def456.js"></script>"#;
    let urls = extract_asset_script_urls(html);
    assert_eq!(urls.len(), 2);
    assert!(urls[0].ends_with("50-abc123.js"));

    let js = r#"foo=1;client_id:"AbCdEf0123456789XyZ1234567890abcd";bar=2"#;
    assert_eq!(
        extract_client_id_from_js(js).as_deref(),
        Some("AbCdEf0123456789XyZ1234567890abcd")
    );
    assert_eq!(extract_client_id_from_js(r#"client_id:"short""#), None);
}

#[test]
fn client_debug_redacts_oauth_token() {
    let client = SoundCloudClient::new(DEFAULT_BASE_URL).expect("build client");
    client.set_oauth_token("super-secret-oauth-token-12345");
    let dbg = format!("{client:?}");
    assert!(dbg.contains("[REDACTED]"));
    assert!(!dbg.contains("super-secret-oauth-token-12345"));
}

#[test]
fn parses_hls_m3u8_master_and_media_segments_and_snip_policy() {
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\nvariant/stream.m3u8\n";
    let base = "https://cf-hls-media.sndcdn.com/playlist/master.m3u8?Policy=abc";
    assert_eq!(
        parse_m3u8_variant_url(master, base).as_deref(),
        Some("https://cf-hls-media.sndcdn.com/playlist/variant/stream.m3u8")
    );

    let media = "#EXTM3U\n#EXT-X-MAP:URI=\"https://cf-hls-media.sndcdn.com/init.mp4\"\n#EXTINF:10.0,\nseg0.m4s\n#EXTINF:10.0,\n/abs/seg1.m4s\n#EXT-X-ENDLIST\n";
    let segs = parse_m3u8_segments(media, "https://cf-hls-media.sndcdn.com/dir/media.m3u8");
    assert_eq!(
        segs,
        vec![
            "https://cf-hls-media.sndcdn.com/init.mp4",
            "https://cf-hls-media.sndcdn.com/dir/seg0.m4s",
            "https://cf-hls-media.sndcdn.com/abs/seg1.m4s",
        ]
    );

    let snip: ApiTrack = serde_json::from_str(r#"{"id":7,"title":"Go+","policy":"SNIP"}"#)
        .expect("valid snip fixture");
    assert!(snip.is_snipped());
    let full: ApiTrack = serde_json::from_str(r#"{"id":8,"title":"Full","policy":"ALLOW"}"#)
        .expect("valid full fixture");
    assert!(!full.is_snipped());
}

#[test]
fn parses_authorized_me_stream_likes_playlists_and_upgrades_artwork() {
    let stream: ApiCollection<ApiStreamEntry> = serde_json::from_str(
        r#"{"collection":[{"type":"track","track":{"id":11,"title":"Feed Track","user":{"id":1,"username":"dj"}}}]}"#,
    )
    .expect("valid stream fixture");
    assert_eq!(stream.collection[0].track.as_ref().unwrap().id, 11);

    let likes: ApiCollection<ApiLikeEntry> = serde_json::from_str(
        r#"{"collection":[{"track":{"id":22,"title":"Liked Track","user":{"id":2,"username":"a"}}}]}"#,
    )
    .expect("valid likes fixture");
    assert_eq!(likes.collection[0].track.as_ref().unwrap().id, 22);

    let pls: ApiCollection<ApiPlaylist> = serde_json::from_str(
        r#"{"collection":[{"id":33,"title":"Night Set","track_count":9,"artwork_url":"https://i1.sndcdn.com/art-large.jpg"}]}"#,
    )
    .expect("valid playlists fixture");
    assert_eq!(pls.collection[0].track_count, 9);
    assert_eq!(
        upgrade_artwork_url("https://i1.sndcdn.com/art-large.jpg", "t500x500"),
        "https://i1.sndcdn.com/art-t500x500.jpg"
    );
}

#[test]
fn skips_block_policy_and_abr_sq_and_prefers_aac160_and_parses_selections() {
    let blocked: ApiTrack = serde_json::from_str(
        r#"{"id":1,"title":"Blocked","policy":"BLOCK","media":{"transcodings":[]}}"#,
    )
    .expect("blocked");
    assert!(!blocked.is_playable());

    let modern: ApiTrack = serde_json::from_str(
        r#"{
          "id": 2,
          "title": "Modern AAC",
          "policy": "ALLOW",
          "media": {
            "transcodings": [
              {"url":"https://api-v2.soundcloud.com/abr","preset":"abr_sq","snipped":false,"format":{"protocol":"hls","mime_type":"audio/mpegurl"}},
              {"url":"https://api-v2.soundcloud.com/aac96","preset":"aac_96k","snipped":false,"format":{"protocol":"hls","mime_type":"audio/mp4; codecs=\"mp4a.40.2\""}},
              {"url":"https://api-v2.soundcloud.com/aac160","preset":"aac_160k","snipped":false,"format":{"protocol":"hls","mime_type":"audio/mp4; codecs=\"mp4a.40.2\""}}
            ]
          }
        }"#,
    )
    .expect("modern");
    assert!(modern.is_playable());
    assert_eq!(
        modern.preferred_transcoding(false).unwrap().preset,
        "aac_160k"
    );

    let sel: ApiCollection<ApiSelection> = serde_json::from_str(
        r#"{"collection":[{"urn":"soundcloud:selections:daily","title":"Mixed for you","items":{"collection":[{"id":"soundcloud:system-playlists:trending-by-genre:trap","title":"Electronic Mix 01","tracks":[]}]}}]}"#,
    )
    .expect("selection");
    assert_eq!(sel.collection[0].title, "Mixed for you");

    let hist: ApiCollection<ApiPlayHistoryItem> =
        serde_json::from_str(r#"{"collection":[{"track":{"id":5,"title":"Recent"}}]}"#)
            .expect("history");
    assert_eq!(hist.collection[0].track.as_ref().unwrap().id, 5);
}

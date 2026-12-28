mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{MockRequest, MockResponse, MockServer};
use rustcloud_api::{
    ApiError, CancellationToken, ClientConfig, MusicProvider, RetryPolicy, SoundCloudClient,
    StreamCodec, StreamProtocol,
};
use serde_json::json;

const CLIENT_ID: &str = "abcdefghijklmnopqrstuvwxyz123456";
const NEW_CLIENT_ID: &str = "zyxwvutsrqponmlkjihgfedcba654321";

const SEARCH_TRACKS: &str = include_str!("fixtures/search_tracks.json");
const TRACK: &str = include_str!("fixtures/track.json");
const USER: &str = include_str!("fixtures/user.json");
const PLAYLIST: &str = include_str!("fixtures/playlist.json");
const COMMENTS: &str = include_str!("fixtures/comments.json");
const WAVEFORM: &str = include_str!("fixtures/waveform.json");
const FEED: &str = include_str!("fixtures/feed.json");
const STREAMS: &str = include_str!("fixtures/streams.json");

fn fast_config(server: &MockServer) -> ClientConfig {
    ClientConfig::default()
        .with_base_urls(server.base_url.clone(), format!("{}/", server.base_url))
        .with_client_id_cache_path(None)
        .with_retry(RetryPolicy::new(2, Duration::ZERO, Duration::ZERO))
        .with_timeout(Duration::from_secs(3))
}

fn scripted_guest_handler(
    request: &MockRequest,
    base: &str,
    expected_search_id: Option<&str>,
) -> Option<MockResponse> {
    match request.path.as_str() {
        "/" => Some(MockResponse::html(
            200,
            r#"<html><head><script src="/assets/app.js"></script></head></html>"#,
        )),
        "/assets/app.js" => Some(MockResponse::text(
            200,
            format!(r#"window.__sc={{client_id:"{CLIENT_ID}"}};"#),
        )),
        "/search/tracks" => {
            let id = request.query_param("client_id").unwrap_or_default();
            if let Some(expected) = expected_search_id
                && id != expected
            {
                return Some(MockResponse::json(
                    401,
                    json!({"errors":[{"error_message":"bad client"}]}).to_string(),
                ));
            }
            let _ = base;
            Some(MockResponse::json(200, SEARCH_TRACKS))
        }
        _ => Some(MockResponse::json(
            404,
            json!({"error":"not found"}).to_string(),
        )),
    }
}

#[tokio::test]
async fn guest_search_fetches_caches_and_reuses_client_id() {
    let server = MockServer::start(|req, base| {
        scripted_guest_handler(req, base, None).expect("handled route")
    });
    let client = SoundCloudClient::with_config(fast_config(&server)).expect("client builds");

    let page = client
        .search_tracks("midnight signal", 10)
        .await
        .expect("search succeeds");
    assert_eq!(page.collection.len(), 2);
    assert_eq!(page.collection[0].id, 42);
    assert_eq!(page.collection[0].user.username, "kaito.fm");
    assert!(page.next_href.is_some());
    assert_eq!(client.cached_client_id().as_deref(), Some(CLIENT_ID));

    let requests = server.requests();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, vec!["/", "/assets/app.js", "/search/tracks"]);
    let search = requests.last().expect("search request");
    assert_eq!(search.query_param("client_id").as_deref(), Some(CLIENT_ID));
    assert_eq!(search.query_param("q").as_deref(), Some("midnight signal"));
    assert_eq!(search.query_param("limit").as_deref(), Some("10"));
    assert_eq!(search.query_param("offset").as_deref(), Some("0"));
    assert_eq!(
        search.query_param("linked_partitioning").as_deref(),
        Some("1")
    );

    client
        .search_tracks_page("second", 5, 2)
        .await
        .expect("second search succeeds");
    assert_eq!(server.request_count(), 4, "client_id must be reused");
}

#[tokio::test]
async fn guest_request_refreshes_client_id_on_401_and_403() {
    let stale = "staleclientid0000000000000000000";
    let server = MockServer::start(move |req, _base| match req.path.as_str() {
        "/search/tracks" => {
            let id = req.query_param("client_id").unwrap_or_default();
            if id == NEW_CLIENT_ID {
                MockResponse::json(200, SEARCH_TRACKS)
            } else {
                MockResponse::json(401, json!({"error":"stale"}).to_string())
            }
        }
        "/" => MockResponse::html(200, r#"<script src="/assets/app.js"></script>"#),
        "/assets/app.js" => {
            MockResponse::text(200, format!(r#"x={{client_id:"{NEW_CLIENT_ID}"}};"#))
        }
        _ => MockResponse::json(404, "{}"),
    });
    let config = fast_config(&server).with_client_id(stale);
    let client = SoundCloudClient::with_config(config).expect("client builds");

    let page = client
        .search_tracks("q", 10)
        .await
        .expect("search succeeds after refresh");
    assert_eq!(page.collection.len(), 2);
    assert_eq!(client.cached_client_id().as_deref(), Some(NEW_CLIENT_ID));

    let requests = server.requests();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        vec!["/search/tracks", "/", "/assets/app.js", "/search/tracks"]
    );
    assert_eq!(requests[0].query_param("client_id").as_deref(), Some(stale));
    assert_eq!(
        requests[3].query_param("client_id").as_deref(),
        Some(NEW_CLIENT_ID)
    );

    // Persistent 403 also refreshes once and then surfaces Forbidden.
    let forbidden = MockServer::start(|req, _base| match req.path.as_str() {
        "/search/tracks" => MockResponse::json(403, json!({"error":"no"}).to_string()),
        "/" => MockResponse::html(200, r#"<script src="/assets/app.js"></script>"#),
        "/assets/app.js" => MockResponse::text(200, format!(r#"client_id:"{NEW_CLIENT_ID}""#)),
        _ => MockResponse::json(404, "{}"),
    });
    let client = SoundCloudClient::with_config(fast_config(&forbidden).with_client_id(stale))
        .expect("client builds");
    let error = client
        .search_tracks("q", 10)
        .await
        .expect_err("403 must fail");
    assert!(matches!(error, ApiError::Forbidden));
    let paths: Vec<String> = forbidden.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(
        paths,
        vec!["/search/tracks", "/", "/assets/app.js", "/search/tracks"]
    );
}

#[tokio::test]
async fn retries_rate_limit_and_server_errors_then_exhausts() {
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    let server = MockServer::start(move |req, _base| match req.path.as_str() {
        "/search/tracks" => {
            let n = handler_calls.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => MockResponse::json(429, json!({"error":"slow down"}).to_string())
                    .header("Retry-After", "0"),
                1 => MockResponse::json(503, json!({"error":"busy"}).to_string()),
                _ => MockResponse::json(200, SEARCH_TRACKS),
            }
        }
        _ => MockResponse::json(404, "{}"),
    });
    let config = fast_config(&server)
        .with_client_id(CLIENT_ID)
        .with_retry(RetryPolicy::new(3, Duration::ZERO, Duration::ZERO));
    let client = SoundCloudClient::with_config(config).expect("client builds");
    let page = client.search_tracks("q", 10).await.expect("retry succeeds");
    assert_eq!(page.collection.len(), 2);
    assert_eq!(server.request_count(), 3);

    let server = MockServer::start(|_req, _base| {
        MockResponse::json(429, json!({"error":"slow down"}).to_string()).header("Retry-After", "5")
    });
    let config = fast_config(&server)
        .with_client_id(CLIENT_ID)
        .with_retry(RetryPolicy::new(1, Duration::ZERO, Duration::ZERO));
    let client = SoundCloudClient::with_config(config).expect("client builds");
    let error = client
        .search_tracks("q", 10)
        .await
        .expect_err("rate limit must fail");
    assert!(matches!(
        error,
        ApiError::RateLimited {
            retry_after: Some(delay)
        } if delay == Duration::from_secs(5)
    ));
    assert_eq!(server.request_count(), 2, "one initial + one retry");
}

#[tokio::test]
async fn cancellation_aborts_inflight_and_precancelled_requests() {
    let server = MockServer::start(|req, _base| match req.path.as_str() {
        "/search/tracks" => {
            std::thread::sleep(Duration::from_millis(150));
            MockResponse::json(200, SEARCH_TRACKS)
        }
        _ => MockResponse::json(404, "{}"),
    });
    let client = Arc::new(
        SoundCloudClient::with_config(
            fast_config(&server)
                .with_client_id(CLIENT_ID)
                .with_retry(RetryPolicy::none()),
        )
        .expect("client builds"),
    );

    let token = CancellationToken::new();
    token.cancel();
    let error = client
        .search_tracks_cancellable("q", 10, 0, &token)
        .await
        .expect_err("pre-cancelled request fails");
    assert!(matches!(error, ApiError::Cancelled));
    assert_eq!(server.request_count(), 0);

    let token = CancellationToken::new();
    let token_for_task = token.clone();
    let task_client = Arc::clone(&client);
    let handle = tokio::spawn(async move {
        task_client
            .search_tracks_cancellable("q", 10, 0, &token_for_task)
            .await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("task must finish promptly")
        .expect("task must not panic");
    assert!(matches!(result, Err(ApiError::Cancelled)));
}

#[tokio::test]
async fn authorized_flows_send_oauth_header_and_parse_models() {
    let server = MockServer::start(
        |req, _base| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/me") => match req.header("authorization") {
                Some("OAuth secret-token") => MockResponse::json(200, USER),
                Some("OAuth other-token") => {
                    MockResponse::json(200, json!({"id":8,"username":"other"}).to_string())
                }
                _ => MockResponse::json(401, json!({"error":"bad token"}).to_string()),
            },
            ("GET", "/me/feed") => MockResponse::json(200, FEED),
            ("GET", "/users/7/likes") => MockResponse::json(200, SEARCH_TRACKS),
            ("GET", "/users/7/playlists") => MockResponse::json(
                200,
                json!({"collection":[
                    {"id":900,"title":"Late night coding","track_count":2}
                ]})
                .to_string(),
            ),
            ("PUT", "/users/7/track_likes/42") => MockResponse::empty(200),
            ("DELETE", "/users/7/track_likes/42") => MockResponse::empty(200),
            ("PUT", "/me/followings/8") => MockResponse::empty(200),
            ("DELETE", "/me/followings/8") => MockResponse::empty(200),
            ("POST", "/tracks/42/comments") => MockResponse::json(
                200,
                json!({
                    "id": 1001,
                    "track_id": 42,
                    "timestamp": 42000,
                    "body": "hello",
                    "user": {"id": 7, "username": "kaito.fm"}
                })
                .to_string(),
            ),
            _ => MockResponse::json(404, json!({"error":"missing"}).to_string()),
        },
    );
    let config = fast_config(&server).with_client_id(CLIENT_ID);
    let client = SoundCloudClient::with_config(config).expect("client builds");
    client.set_oauth_token("secret-token");
    assert!(client.has_oauth_token());
    assert!(!format!("{client:?}").contains("secret-token"));

    let me = client.me().await.expect("me");
    assert_eq!(me.id, 7);
    let feed = client.feed(10, 0).await.expect("feed");
    assert_eq!(feed.collection.len(), 2);
    assert_eq!(feed.collection[0].track().map(|track| track.id), Some(42));
    let likes = client.likes(7, 10, 0).await.expect("likes");
    assert_eq!(likes.collection[0].id, 42);
    let playlists = client.user_playlists(7, 10).await.expect("playlists");
    assert_eq!(playlists.collection[0].track_count, 2);

    client.like_track(42).await.expect("like");
    client.unlike_track(42).await.expect("unlike");
    client
        .follow_user(7)
        .await
        .expect_err("self-follow rejected");
    client.follow_user(8).await.expect("follow");
    client.unfollow_user(8).await.expect("unfollow");
    let comment = client
        .comment(42, "hello", Some(42_000))
        .await
        .expect("comment");
    assert_eq!(comment.id, 1001);
    assert_eq!(comment.body, "hello");

    let other = client
        .validate_oauth_token("other-token")
        .await
        .expect("validate token");
    assert_eq!(other.username, "other");
    // Validation must not replace the stored token.
    assert_eq!(client.me().await.expect("still secret-token").id, 7);
    let bad = client
        .validate_oauth_token("bad-token")
        .await
        .expect_err("bad token rejected");
    assert!(matches!(bad, ApiError::Unauthorized));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|req| req.path == "/")
            .count(),
        0,
        "explicit token validation must not refetch client_id"
    );

    let requests = server.requests();
    let mut me_headers: Vec<Option<&str>> = requests
        .iter()
        .filter(|req| req.path == "/me")
        .map(|req| req.header("authorization"))
        .collect();
    // like/unlike/follow/unfollow resolve me.id via /me; collapse consecutive secret-token calls.
    me_headers.dedup();
    assert_eq!(
        me_headers,
        vec![
            Some("OAuth secret-token"),
            Some("OAuth other-token"),
            Some("OAuth secret-token"),
            Some("OAuth bad-token"),
        ]
    );
    for req in &requests {
        if req.path != "/me" && (req.path == "/me/feed" || req.method != "GET") {
            assert_eq!(
                req.header("authorization"),
                Some("OAuth secret-token"),
                "missing auth header on {} {}",
                req.method,
                req.path
            );
        }
    }
    let comment_request = requests
        .iter()
        .find(|req| req.method == "POST" && req.path == "/tracks/42/comments")
        .expect("comment request");
    let body: serde_json::Value =
        serde_json::from_str(&comment_request.body).expect("comment body json");
    assert_eq!(body["comment"]["body"], "hello");
    assert_eq!(body["comment"]["timestamp"], 42_000);
    let methods: Vec<(&str, &str)> = requests
        .iter()
        .map(|req| (req.method.as_str(), req.path.as_str()))
        .collect();
    assert!(methods.contains(&("PUT", "/users/7/track_likes/42")));
    assert!(methods.contains(&("DELETE", "/users/7/track_likes/42")));
    assert!(methods.contains(&("PUT", "/me/followings/8")));
    assert!(methods.contains(&("DELETE", "/me/followings/8")));

    // Guest mode must refuse token-required operations before any request.
    let guest_server = MockServer::start(|_req, _base| MockResponse::empty(200));
    let guest = SoundCloudClient::with_config(fast_config(&guest_server).with_client_id(CLIENT_ID))
        .expect("guest builds");
    let error = guest.like_track(42).await.expect_err("token required");
    assert!(matches!(error, ApiError::TokenRequired(_)));
    assert_eq!(guest_server.request_count(), 0);
}

#[tokio::test]
async fn track_waveform_comments_streams_and_resolve() {
    let server = MockServer::start(|req, base| match req.path.as_str() {
        "/tracks/42" => {
            let track = json!({
                "id": 42,
                "title": "Midnight Signal (Edit)",
                "duration": 258000,
                "genre": "Electronic",
                "policy": "ALLOW",
                "waveform_url": format!("{base}/wave/abc.json"),
                "user": {"id": 7, "username": "kaito.fm"},
                "media": {
                    "transcodings": [
                        {
                            "url": format!("{base}/media/1/stream/opus"),
                            "preset": "opus_0_0",
                            "snipped": false,
                            "format": {"protocol": "hls", "mime_type": "audio/ogg; codecs=\"opus\""}
                        },
                        {
                            "url": format!("{base}/media/1/stream/mp3"),
                            "preset": "mp3_0_1",
                            "snipped": false,
                            "format": {"protocol": "progressive", "mime_type": "audio/mpeg"}
                        }
                    ]
                }
            });
            MockResponse::json(200, track.to_string())
        }
        "/media/1/stream/opus" => {
            MockResponse::json(200, json!({"url":"https://cdn.test/opus.m3u8"}).to_string())
        }
        "/media/1/stream/mp3" => {
            MockResponse::json(200, json!({"url":"https://cdn.test/song.mp3"}).to_string())
        }
        "/wave/abc.json" => MockResponse::text(200, WAVEFORM),
        "/tracks/42/comments" => MockResponse::json(200, COMMENTS),
        "/tracks/42/streams" => MockResponse::json(200, STREAMS),
        "/resolve" => MockResponse::json(
            200,
            json!({"kind":"playlist","id":900,"title":"Late night coding","track_count":2})
                .to_string(),
        ),
        "/search/users" => MockResponse::json(
            200,
            json!({"collection":[{ "id":7,"username":"kaito.fm"}]}).to_string(),
        ),
        _ => MockResponse::json(404, json!({"error":"missing"}).to_string()),
    });
    let config = fast_config(&server).with_client_id(CLIENT_ID);
    let client = SoundCloudClient::with_config(config).expect("client builds");

    let track = client.track(42).await.expect("track");
    assert_eq!(track.user.username, "kaito.fm");
    assert_eq!(track.duration_secs(), 258);
    assert!(track.is_playable());
    assert_eq!(
        track.preferred_transcoding(true).map(|t| t.preset.as_str()),
        Some("opus_0_0")
    );
    assert_eq!(
        track
            .preferred_transcoding(false)
            .map(|t| t.preset.as_str()),
        Some("mp3_0_1")
    );

    let waveform = client.waveform(&track).await.expect("waveform");
    assert_eq!(waveform.samples.len(), 8);
    assert_eq!(waveform.width, 1400);

    let comments = client.timed_comments(42).await.expect("comments");
    let timestamps: Vec<u64> = comments.iter().map(|c| c.timestamp).collect();
    assert_eq!(timestamps, vec![42_000, 96_000, 178_000]);

    let streams = client.streams(42).await.expect("streams");
    assert_eq!(streams.progressive.len(), 2);

    let opus = client
        .stream_url(42, StreamCodec::Opus)
        .await
        .expect("opus stream");
    assert_eq!(opus.url, "https://cdn.test/opus.m3u8");
    assert_eq!(opus.protocol, StreamProtocol::Hls);
    let mp3 = client
        .stream_url(42, StreamCodec::Mp3)
        .await
        .expect("mp3 stream");
    assert_eq!(mp3.url, "https://cdn.test/song.mp3");
    assert_eq!(mp3.protocol, StreamProtocol::Progressive);
    assert_eq!(mp3.codec, Some(StreamCodec::Mp3));

    let resolved = client
        .resolve("https://soundcloud.com/kaito-fm/sets/late-night-coding")
        .await
        .expect("resolve");
    assert!(
        matches!(resolved, rustcloud_api::ResolvedResource::Playlist(p) if p.id.as_ref().and_then(|v| v.as_u64()) == Some(900))
    );

    // Trait object usability through MusicProvider.
    let users = MusicProvider::search_users(&client, "kaito", 5, 0)
        .await
        .expect("users");
    assert_eq!(users.collection[0].username, "kaito.fm");

    // Resolve request carried the encoded url + client_id.
    let resolve_req = server
        .requests()
        .into_iter()
        .find(|req| req.path == "/resolve")
        .expect("resolve request");
    assert_eq!(
        resolve_req.query_param("url").as_deref(),
        Some("https://soundcloud.com/kaito-fm/sets/late-night-coding")
    );
    assert_eq!(
        resolve_req.query_param("client_id").as_deref(),
        Some(CLIENT_ID)
    );
    // Fixture with legacy inputs remains parseable too.
    let _ = serde_json::from_str::<rustcloud_api::ApiTrack>(TRACK).expect("track fixture");
    let _ = serde_json::from_str::<rustcloud_api::ApiPlaylist>(PLAYLIST).expect("playlist fixture");
}

#[tokio::test]
async fn client_id_cache_persists_and_skips_refetch() {
    let cache_dir =
        std::env::temp_dir().join(format!("rustcloud-api-client-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache_dir);
    let cache_path = cache_dir.join("client_id.txt");

    let server = MockServer::start(|req, base| {
        scripted_guest_handler(req, base, None).expect("handled route")
    });

    let config = fast_config(&server).with_client_id_cache_path(Some(cache_path.clone()));
    let client = SoundCloudClient::with_config(config).expect("client builds");
    client
        .search_tracks("first", 10)
        .await
        .expect("first search");
    let cached = std::fs::read_to_string(&cache_path).expect("cache file exists");
    assert_eq!(cached.trim(), CLIENT_ID);
    drop(client);

    let config = fast_config(&server).with_client_id_cache_path(Some(cache_path.clone()));
    let client = SoundCloudClient::with_config(config).expect("second client builds");
    assert_eq!(client.cached_client_id().as_deref(), Some(CLIENT_ID));
    client
        .search_tracks("second", 10)
        .await
        .expect("second search");
    let requests = server.requests();
    let methods: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        methods,
        vec!["/", "/assets/app.js", "/search/tracks", "/search/tracks"]
    );
    let _ = std::fs::remove_dir_all(&cache_dir);
}

#[tokio::test]
async fn maps_http_errors_and_sanitizes_network_errors() {
    let server = MockServer::start(|req, _base| match req.path.as_str() {
        "/tracks/401" => MockResponse::json(401, json!({"error":"nope"}).to_string()),
        "/tracks/403" => MockResponse::json(403, json!({"error":"nope"}).to_string()),
        "/tracks/404" => MockResponse::json(404, json!({"error":"nope"}).to_string()),
        "/tracks/418" => MockResponse::json(
            418,
            json!({"errors":[{"error_message":"teapot"}]}).to_string(),
        ),
        _ => MockResponse::json(404, "{}"),
    });
    let config = fast_config(&server).with_client_id(CLIENT_ID);
    let client = SoundCloudClient::with_config(config).expect("client builds");
    client.set_oauth_token("token");
    assert!(matches!(
        client.track(401).await,
        Err(ApiError::Unauthorized)
    ));
    assert!(matches!(client.track(403).await, Err(ApiError::Forbidden)));
    assert!(matches!(client.track(404).await, Err(ApiError::NotFound)));
    match client.track(418).await {
        Err(ApiError::Http { status, message }) => {
            assert_eq!(status, 418);
            assert_eq!(message, "teapot");
        }
        other => panic!("unexpected result: {other:?}"),
    }

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let config = ClientConfig::default()
        .with_base_urls(format!("http://{addr}"), "http://127.0.0.1:1/")
        .with_client_id_cache_path(None)
        .with_client_id(CLIENT_ID)
        .with_retry(RetryPolicy::none())
        .with_timeout(Duration::from_secs(2));
    let client = SoundCloudClient::with_config(config).expect("client builds");
    let error = client.track(1).await.expect_err("connection refused");
    assert!(matches!(error, ApiError::Network(_)));
    let rendered = error.to_string();
    assert!(
        !rendered.contains(CLIENT_ID),
        "client_id leaked: {rendered}"
    );
}

# Data Locations and Security

## Local files (Windows)

All runtime state lives under `%LOCALAPPDATA%\RustCloud\`:

| Path | Contents |
| --- | --- |
| `rustcloud.sqlite` | Track/artist metadata, local playlists, local likes, listening history, lyrics cache, offline index, settings. |
| `cache\` | LRU disk cache for artwork and streamed audio segments. |
| `offline\` | Pinned offline downloads (excluded from LRU eviction). |
| `lyrics\` | User-exported and imported `.lrc` files. |
| `models\` | Optional `whisper.cpp`, `GigaAM v3`, and `sherpa-onnx` binaries/models. |
| `client_id.txt` | Cached public guest `client_id` (not a secret). |
| `logs\rustcloud.log` | Diagnostic log for API, HLS, audio, cache, and ASR errors. |

## Credentials and logging

- `oauth_token` is stored **only** in the OS Keyring (Windows Credential Manager via `keyring`). It is never written to SQLite, config files, or logs.
- `ClientConfig`'s `Debug` implementation redacts `oauth_token`.
- `logger.rs` masks `OAuth <token>`, `oauth_token=...`, and `client_id=...` fragments before writing to disk.
- Network diagnostics for write failures record method, path without query parameters, HTTP status, and a truncated response snippet.

## Third-party boundaries

- RustCloud does not run any backend server, telemetry, or analytics.
- RustCloud does not route tokens through external relay servers.
- Features gated by CAPTCHA or DataDome (comments, `POST /me/followings/{id}`) are not bypassed; follows fall back to local SQLite storage.

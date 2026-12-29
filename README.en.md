<p align="center">
  <img src="design/logo.svg" alt="RustCloud logo" width="88" height="88" />
</p>

<h1 align="center">RustCloud</h1>

<p align="center">
  <a href="README.md">Русский</a> · <strong>English</strong>
</p>

<p align="center">
  Native SoundCloud desktop client for Windows built with Rust and the Rune GPU UI.
</p>

<p align="center">
  <a href="https://github.com/rustcloud-app/RustCloud/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/rustcloud-app/RustCloud/actions/workflows/ci.yml/badge.svg" /></a>
  <a href="https://github.com/rustcloud-app/RustCloud/releases"><img alt="Release" src="https://img.shields.io/github/v/release/rustcloud-app/RustCloud?include_prereleases&label=release&color=orange" /></a>
  <img alt="Rust 1.99.1" src="https://img.shields.io/badge/rust-1.99.1-orange?logo=rust&logoColor=white" />
  <img alt="Windows" src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" />
  <img alt="License MIT" src="https://img.shields.io/badge/license-MIT-blue" />
</p>

RustCloud plays SoundCloud tracks directly without Electron, Chromium, or an embedded browser. Audio decoding, 10-band EQ, FFT analysis, HTTP streaming, and local SQLite storage all run off the UI thread.

## Implemented features

| Area | Details |
| --- | --- |
| **Audio engine** | `symphonia` (MP3, AAC, Ogg/Vorbis, Opus/WebM, FLAC, WAV) + `cpal` over a lock-free ring buffer (`rtrb`), HLS `.m3u8` streaming with exact `#EXTINF` seeking, 10-band biquad EQ, loudness normalization, output device picker. |
| **UI and navigation** | GPU rendering on pinned `anomalyco/rune`, Home / Trends / Feed / Library / Artist / Track / Settings screens, floating player dock with live FFT waveform, `Ctrl+K` search and URL resolver, custom square window controls, tray flyout menu, mouse back/forward buttons. |
| **Live Lyrics** | Online lookup (`lrclib.net` primary, NetEase fallback), fullscreen karaoke, local transcription via `whisper.cpp` (`Base`, `Small`, `Turbo`) or Sber `GigaAM v3 INT8` (`sherpa-onnx` with SentencePiece token timestamps), per-run model/language override without changing defaults. |
| **LRC editor** | Text and exact `MM:SS.cs` timestamp editing, click timestamp to stamp current playback position, ±0.5 s nudge, split/delete lines, `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z` (including Russian layout), revert to snapshot, reset to `lrclib.net`, auto-save to SQLite and disk, native Windows Import/Export dialogs. |
| **Library and cache** | SoundCloud likes, local likes and playlists in SQLite (with real cover hydration), listening history, dislikes, reposts, LRU cover/audio cache, separate non-evicted offline downloads folder. |
| **Privacy and auth** | Guest mode with automatic `client_id` extraction; optional sign-in storing `oauth_token` only in Windows Credential Manager (`keyring`). Logs redact `OAuth`, `oauth_token`, and `client_id`. |

## Architecture

```mermaid
flowchart LR
    UI["UI thread (Rune / wgpu)"] -->|BackendCmd| BG["Coordinator and Tokio Runtime"]
    BG --> API["rustcloud-api (SoundCloud v2 + LRCLIB)"]
    BG --> DB["rustcloud-storage (SQLite WAL + DiskCache + Keyring)"]
    BG --> AUD["rustcloud-audio (symphonia + EQ + FFT)"]
    AUD -->|rtrb lock-free ring| OUT["cpal audio thread"]
    BG -->|BackendEvent| UI
```

Workspace crates: `rustcloud-core`, `rustcloud-theme`, `rustcloud-storage`, `rustcloud-api`, `rustcloud-audio`, `rustcloud-auth`, `rustcloud-platform`, `rustcloud-app`. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (Russian) for details.

## Quick start (Windows)

Requirements: Rust `1.99.1` (pinned in `rust-toolchain.toml`), MSVC Build Tools, and Windows 10/11 with DirectX 12 or Vulkan.

```powershell
# Format check, clippy (-D warnings), and workspace tests
.\scripts\check.ps1

# Run the app
cargo run -p rustcloud-app

# Build release binary (LTO + strip)
cargo build --release -p rustcloud-app
```

Output binary: `target\release\rustcloud-app.exe`.

## Measured numbers (`v0.1.0`, release Windows x64)

| Metric | Measured | Target |
| --- | --- | --- |
| `rustcloud-app.exe` size (stripped, thin LTO, bundled fonts) | `59.19 MB` | `< 25 MB` (exceeded due to `rune` / `wgpu` / `parley` / fonts) |
| Portable archive `rustcloud-win-x64.zip` | `25.19 MB` | - |
| Peak Working Set on startup (release) | `98.9 - 108.3 MB` | `< 120 MB` |
| Cold start / Eco idle CPU | measured on live window | `< 400 ms` / `< 0.5%` |

<details>
<summary><strong>Keyboard shortcuts</strong></summary>

| Key | Action |
| --- | --- |
| `Space` | Play / Pause |
| `Ctrl+K` | Search and open SoundCloud links |
| `Esc` | Close overlay or exit LRC editing |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo in `.lrc` editor |
| Media keys | Play / Pause / Next / Prev |
| Mouse back / forward | Navigate screen history |

</details>

<details>
<summary><strong>Known SoundCloud API limits</strong></summary>

RustCloud does not bypass CAPTCHAs, solve PoW challenges, or proxy user tokens through third-party servers.

- **Timed comments (`POST /tracks/{id}/comments`)**: gated by CAPTCHA, sending is disabled.
- **Server-side follow (`POST /me/followings/{id}`)**: SoundCloud returns `HTTP 403` with a DataDome CAPTCHA (`geo.captcha-delivery.com`). Unfollow (`DELETE`) works server-side; new follows are stored locally in SQLite.
- **Likes and reposts**: sent directly to SoundCloud with local SQLite fallback on `403` / `404`.

</details>

## Documentation (Russian)

- [ROADMAP.md](ROADMAP.md)
- [Design.md](Design.md)
- [CHANGELOG.md](CHANGELOG.md)
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- [docs/LYRICS.md](docs/LYRICS.md)
- [docs/DATA_AND_SECURITY.md](docs/DATA_AND_SECURITY.md)

## License

Licensed under [MIT](LICENSE). RustCloud is an independent client and is not affiliated with SoundCloud.

<p align="center">
  <img src="design/logo.svg" alt="RustCloud logo" width="88" height="88" />
</p>

<h1 align="center">RustCloud</h1>

<p align="center">
  Native Windows desktop client for SoundCloud written in Rust with a GPU-accelerated Rune interface.
</p>

<p align="center">
  <a href="https://github.com/rustcloud-app/RustCloud/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/rustcloud-app/RustCloud/actions/workflows/ci.yml/badge.svg" /></a>
  <a href="https://github.com/rustcloud-app/RustCloud/releases"><img alt="Release" src="https://img.shields.io/github/v/release/rustcloud-app/RustCloud?include_prereleases&label=release&color=orange" /></a>
  <img alt="Rust 1.99.1" src="https://img.shields.io/badge/rust-1.99.1-orange?logo=rust&logoColor=white" />
  <img alt="Windows" src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" />
  <img alt="License MIT" src="https://img.shields.io/badge/license-MIT-blue" />
</p>

RustCloud plays SoundCloud tracks directly without Electron, Chromium, or a bundled browser runtime. Audio decoding, 10-band EQ, FFT analysis, HTTP streaming, and local SQLite persistence all run off the UI thread.

## What works today

| Area | Details |
| --- | --- |
| **Audio engine** | `symphonia` (MP3, AAC, Ogg/Vorbis, Opus/WebM, FLAC, WAV) + `cpal` lock-free ring buffer (`rtrb`), HLS `.m3u8` streaming with timed `#EXTINF` seeking, 10-band biquad EQ, loudness normalization, output device picker. |
| **UI and navigation** | GPU rendering on pinned `anomalyco/rune`, Home / Trends / Feed / Library / Artist / Track / Settings routes, floating Player Dock with live FFT waveform, `Ctrl+K` search and `/resolve` URL preview, custom frameless window controls, system tray flyout, mouse back/forward buttons. |
| **Live Lyrics** | Online lookup (`lrclib.net` primary, NetEase fallback), fullscreen Karaoke view, local transcription via `whisper.cpp` (`Base`, `Small`, `Turbo`) or Sber `GigaAM v3 INT8` (`sherpa-onnx`, SentencePiece token timestamps split into phrase-level `.lrc` lines), per-run model/language override without changing Settings defaults. |
| **LRC Editor** | Inline text and `MM:SS.cs` timestamp editing, tap-to-sync, ±0.5 s nudge, split/delete line, `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z` (including Cyrillic layout), snapshot Cancel, reset to `lrclib.net`, `.lrc` import/export. |
| **Library and cache** | SoundCloud likes, local SQLite likes and playlists (hydrated with real artwork), listening history, dislikes, reposts, LRU cover/audio cache, separate non-evicted offline downloads folder. |
| **Privacy and auth** | Guest browsing with automatic `client_id` extraction; optional OAuth session stored only in Windows Credential Manager (`keyring`). Logs mask `OAuth`, `oauth_token`, and `client_id`. |

## Architecture

```mermaid
flowchart LR
    UI["UI Thread (Rune / wgpu)"] -->|BackendCmd| BG["Coordinator & Tokio Runtime"]
    BG --> API["rustcloud-api (SoundCloud v2 + LRCLIB)"]
    BG --> DB["rustcloud-storage (SQLite WAL + DiskCache + Keyring)"]
    BG --> AUD["rustcloud-audio (symphonia + EQ + FFT)"]
    AUD -->|rtrb lock-free ring| OUT["cpal Audio Output Thread"]
    BG -->|BackendEvent| UI
```

Workspace crates: `rustcloud-core`, `rustcloud-theme`, `rustcloud-storage`, `rustcloud-api`, `rustcloud-audio`, `rustcloud-auth`, `rustcloud-app`. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for threading invariants and crate boundaries.

## Quick start (Windows)

Prerequisites: Rust `1.99.1` (pinned in `rust-toolchain.toml`), MSVC build tools, and a Windows 10/11 machine with DirectX 12 or Vulkan support.

```powershell
# Run formatting, clippy (-D warnings), and all workspace tests
.\scripts\check.ps1

# Run the desktop app
cargo run -p rustcloud-app

# Build a stripped LTO release binary
cargo build --release -p rustcloud-app
```

Release binary output: `target\release\rustcloud-app.exe`.

## Performance targets

Targets tracked for release builds on Windows:

| Metric | Target |
| --- | --- |
| Cold start to first frame | `< 400 ms` |
| Idle RAM | `< 80 MB` |
| Playback RAM | `< 120 MB` |
| Playback CPU (visible UI) | `< 2.5%` |
| Background / tray CPU (Eco mode) | `< 0.5%` |
| Release binary size | `< 25 MB` |

<details>
<summary><strong>Keyboard shortcuts</strong></summary>

| Shortcut | Action |
| --- | --- |
| `Space` | Play / Pause |
| `Ctrl+K` | Open search and URL resolver |
| `Esc` | Close active overlay or exit LRC editing |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo inside the LRC editor |
| Media keys | Play / Pause / Next / Previous |
| Mouse Back / Forward | Navigate route history |

</details>

<details>
<summary><strong>Known SoundCloud API limitations</strong></summary>

RustCloud does not bypass CAPTCHAs, solve proof-of-work challenges, or route user tokens through third-party relay servers.

- **Timed comments (`POST /tracks/{id}/comments`)**: gated by CAPTCHA, so comment posting is disabled in the UI.
- **Server-side follow (`POST /me/followings/{id}`)**: SoundCloud responds with `HTTP 403` and a DataDome CAPTCHA URL (`geo.captcha-delivery.com`). Unfollowing (`DELETE`) succeeds on the server; new follows are saved locally in SQLite so your selection is preserved.
- **Likes and reposts**: sent directly to SoundCloud with local SQLite fallback when a track returns `403` or `404`.

</details>

## Documentation

- [ROADMAP.md](ROADMAP.md): completed milestones and upcoming releases.
- [Design.md](Design.md): visual system, typography (`Inter` + `OpenMono`), and layout rules.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crate layout, threads, and build configuration.
- [docs/LYRICS.md](docs/LYRICS.md): online lookup, `whisper.cpp`, `GigaAM v3`, and LRC editor.
- [docs/DATA_AND_SECURITY.md](docs/DATA_AND_SECURITY.md): local paths, Windows Credential Manager, and redaction.

## License

Released under the [MIT License](LICENSE). RustCloud is an independent client and is not affiliated with SoundCloud.

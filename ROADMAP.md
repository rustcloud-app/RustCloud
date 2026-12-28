# Roadmap

Tracks what is already shipped in `0.1.0` and what comes next before and after `v1.0`.

## Completed (`0.1.0`)

- Native Rune GPU shell with recessed sidebar, floating Player Dock, custom frameless window controls, and system tray flyout.
- Guest browsing via automatic `client_id` extraction and optional OAuth session stored in Windows Credential Manager.
- Progressive MP3 and HLS `.m3u8` streaming with timed `#EXTINF` seek, lock-free `cpal` output, 10-band biquad EQ, loudness normalization, and live FFT waveform.
- Home, Trends, Feed, Library (SoundCloud likes, local likes, local playlists, listening history), Artist profile (with real `visual_url` banners), Track view, and Settings.
- Live Lyrics with `lrclib.net` + NetEase lookup, fullscreen Karaoke view, `whisper.cpp` (`Base` / `Small` / `Turbo`), Sber `GigaAM v3 INT8` (`sherpa-onnx` with SentencePiece token timestamps), per-run picker, and a full LRC editor (undo/redo, cancel, reset to `lrclib.net`, import/export).
- Separate LRU cache and non-evicted offline downloads manager, plus share-with-timestamp (`#t=MM:SS`).
- CI workflow (`fmt`, `clippy`, `test`), release packaging workflow, and structured GitHub Issue templates.

## Next (v0.2 to v1.0)

- [ ] **GitHub Organization & Bug Report button**: move repositories into the project organization and add a "Report a bug" button in Settings that opens a pre-filled issue form (version and environment only, never `oauth_token`).
- [ ] **Long-track auto-resume**: seek automatically to the saved position when reopening tracks longer than 15 minutes (saving and loading in SQLite is already wired).
- [ ] **Windows SMTC and background global hotkeys**: native OS media overlay and system-wide shortcuts when the window is unfocused.
- [ ] **Performance benchmark sweep**: record actual cold start, idle/playback RAM, CPU, Eco-mode tray CPU, and stripped binary size against the targets in `README.md`.
- [ ] **OTA updater**: in-app update dialog with version, changelog, download progress, and minimized progress strip above the sidebar profile card (with SHA-256 verification before restart).
- [ ] **Installer packaging**: portable zip (automated in `release.yml`) plus optional MSI/NSIS installer and user theme guide.

## Later (`v1.x`)

- [ ] **Linux and macOS platform adapters**: MPRIS on Linux and `MPNowPlayingInfoCenter` on macOS behind the platform layer.
- [ ] **Optional vocal separation before ASR**: evaluate `sherpa-onnx-offline-source-separation` to improve lyrics accuracy on dense mixes.
- [ ] **Crossfade tuning and backup/restore**: JSON export/import of settings, themes, and EQ presets (excluding `oauth_token`).
- [ ] **Extended search filters**: duration, upload date, and downloadable status filters.

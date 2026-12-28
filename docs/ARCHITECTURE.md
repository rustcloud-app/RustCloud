# Architecture

RustCloud is a 7-crate Rust workspace targeting Windows first with strict thread separation.

## Workspace crates

| Crate | Responsibility |
| --- | --- |
| `rustcloud-core` | Pure domain types, routes, genres, waveform helpers, LRC parser/formatter, and timestamp utilities. Zero UI or network I/O. |
| `rustcloud-theme` | Semantic design tokens, built-in dark/light palettes, contrast checks, and color packing. |
| `rustcloud-storage` | SQLite WAL database (tracks, artists, playlists, history, likes cache, lyrics cache, offline index, settings), LRU disk cache, and OS Keyring wrapper (`keyring`). |
| `rustcloud-api` | Async SoundCloud v2 client (`reqwest` + `rustls`), automatic guest `client_id` discovery and refresh, HLS `.m3u8` parsing, `lrclib.net` + NetEase lyrics lookup, and resumable streaming downloads. |
| `rustcloud-audio` | `symphonia` decoder, `cpal` output thread, lock-free `rtrb` ring buffer, 10-band biquad EQ, loudness normalization, and `rustfft` spectrum analysis. |
| `rustcloud-auth` | Isolated helper binary for the optional interactive sign-in window. |
| `rustcloud-app` | Rune UI shell, state store, screens, unified SVG icon catalog, redacted logger, and background command coordinator. |

## Threading invariants

1. **The UI thread never blocks** on network, disk, decoding, or SQLite I/O. All side effects cross `mpsc` channels (`BackendCmd` in, `BackendEvent` out).
2. **The `cpal` audio thread never allocates or locks a `Mutex`.** It reads decoded samples from an `rtrb` lock-free ring buffer and applies precomputed biquad coefficients.
3. **Eco mode pauses visual work.** When minimized to the tray or running in Eco mode, FFT computation and ambient shader updates stop while audio keeps playing.
4. **No `unsafe` in domain or UI crates.** The workspace enforces `unsafe_code = "deny"` and `await_holding_lock = "deny"`.

## Build profiles

- `rust-toolchain.toml` pins Rust `1.99.1` (required by the pinned `anomalyco/rune` revision `fe9b5cfd5409a32d66958d3ecad4645197ae2c75`).
- Dev builds compile external dependencies at `opt-level = 2` so `cargo run` stays responsive with GPU rendering.
- Release builds use `lto = "thin"`, `strip = true`, and `codegen-units = 1`.

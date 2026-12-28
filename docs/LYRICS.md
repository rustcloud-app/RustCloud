# Live Lyrics and LRC Editor

RustCloud resolves lyrics in layers so online databases handle common releases instantly and local models cover SoundCloud exclusives and demos.

## Resolution order

1. **Local SQLite cache (`lyrics_cache`)**: instant load by `track_id`, preserving manual edits.
2. **`lrclib.net` (primary online source)**: matches cleaned title/artist plus duration tolerance. Also retries swapped `Track - Artist` forms and stripped parenthetical tags (such as `(prod. ...)` or `[demo]`), while preserving dotted names like `g.a.d`.
3. **NetEase public API (fallback)**: requires strict title overlap and duration tolerance to avoid attaching unrelated tracks.
4. **Local ASR (manual trigger)**: runs only when you click **Recognize** and never loads the UI or audio thread.

## Local ASR engines

Settings -> **Text and Karaoke** splits both engines into independent cards with separate status, progress, and download actions:

| Engine | Model and runtime | Best for |
| --- | --- | --- |
| **whisper.cpp** | `ggml-base.bin` (~142 MB), `ggml-small.bin` (~466 MB), or `ggml-large-v3-turbo-q5_0.bin` (~547 MB) + `whisper-cli.exe` | Multilingual tracks and quick switching (`Auto`, `RU`, `EN`). |
| **GigaAM v3 (Sber)** | `gigaam_v3_e2e_ctc_int8.onnx` (~320 MB) + `gigaam_v3_e2e_ctc_tokens.txt` + `sherpa-onnx` (~24 MB) | Russian vocals, slang, and speech over background music. |

Audio is preprocessed through a vocal-conditioning chain (mid/side emphasis, 2-stage 110 Hz high-pass filter, 7 kHz low-pass filter, 3:1 soft compressor, and `-1.5 dBFS` normalization) into 16 kHz mono WAV before inference.

For GigaAM v3, long tracks are cut near quiet RMS valleys (~22 s segments), decoded in a single `sherpa-onnx-offline.exe` invocation (model loads once), and converted from SentencePiece `▁` token timestamps into phrase-level `.lrc` lines broken on pauses, punctuation, and line-length bounds.

Downloads use `Accept-Encoding: identity`, HTTP `Range` resume from `.part` files, and up to 6 retry attempts.

## Per-run override

Beside **Recognize**, a dropdown lets you pick a model (`Base`, `Small`, `Turbo`, `GigaAM`) and language (`Auto`, `RU`, `EN`) for the current track without changing your defaults in Settings.

## LRC Editor

- Click any timestamp to stamp the current playback time, or nudge by `-0.5 s` / `+0.5 s`.
- Click a line to edit both text and exact `MM:SS.cs` timestamp (lines re-sort automatically on save).
- Toolbar supports adding a line at the current playback time, splitting a line in half, deleting lines, Undo (`Ctrl+Z`), Redo (`Ctrl+Y` / `Ctrl+Shift+Z`), snapshot Cancel, and **Reset to lrclib.net**.
- Import and Export read/write `.lrc` files under `%LOCALAPPDATA%\RustCloud\lyrics\`.

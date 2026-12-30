//! Lock-free `symphonia` decoder + `cpal` RT audio output engine.
//!
//! RT invariant: the `cpal` callback never allocates and never locks a `Mutex`.
//! It only pops interleaved `f32` samples from `rtrb`, reads atomics, applies EQ, and soft-limits.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use rtrb::RingBuffer;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use thiserror::Error;

use crate::dsp::{EqBank, EqPreset, soft_limit};
use crate::fft::{FFT_BANDS, FFT_SIZE, SpectrumAnalyzer};

const RING_CAPACITY_SAMPLES: usize = 48_000 * 2 / 5; // ~200 ms stereo 48 kHz for tight FFT/seek sync
const FFT_HOP: usize = 1024; // ~47 Hz at 48 kHz: smooth spectrum with 4x fewer FFTs than 256.

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio decode error: {0}")]
    Decode(String),
    #[error("audio device error: {0}")]
    Device(String),
    #[error("no audio track found in media")]
    NoTrack,
}

/// Read-only snapshot polled by the UI thread without blocking audio playback.
#[derive(Debug, Clone)]
pub struct AudioSnapshot {
    pub playing: bool,
    pub finished: bool,
    pub position_secs: f32,
    pub duration_secs: f32,
    pub fft_bands: [f32; FFT_BANDS],
}

/// Shared lock-free control atomics between UI, decoder thread, and RT callback.
struct SharedState {
    playing: AtomicBool,
    stop: AtomicBool,
    finished: AtomicBool,
    eco: AtomicBool,
    seek_pending: AtomicBool,
    seek_ratio_bits: AtomicU32,
    flush_gen: AtomicU32,
    volume_bits: AtomicU32,
    eq_gen: AtomicU32,
    eq_gains_bits: [AtomicU32; 10],
    position_ms: AtomicU32,
    duration_ms: AtomicU32,
    fft_bits: [AtomicU32; FFT_BANDS],
    // Error path, output device selection, and seamless head-to-full swap — never locked in RT callback.
    last_error: Mutex<Option<String>>,
    output_device: Mutex<Option<String>>,
    pending_swap: Mutex<Option<(Vec<u8>, Option<String>)>>,
    /// When playing a prefetched HLS head, wait briefly at EOF for the full download swap.
    is_preview: AtomicBool,
}

impl SharedState {
    fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            eco: AtomicBool::new(false),
            seek_pending: AtomicBool::new(false),
            seek_ratio_bits: AtomicU32::new(0.0_f32.to_bits()),
            flush_gen: AtomicU32::new(0),
            volume_bits: AtomicU32::new(0.78_f32.to_bits()),
            eq_gen: AtomicU32::new(0),
            eq_gains_bits: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            position_ms: AtomicU32::new(0),
            duration_ms: AtomicU32::new(0),
            fft_bits: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            last_error: Mutex::new(None),
            output_device: Mutex::new(None),
            pending_swap: Mutex::new(None),
            is_preview: AtomicBool::new(false),
        }
    }

    fn set_error(&self, msg: String) {
        if let Ok(mut guard) = self.last_error.lock() {
            *guard = Some(msg);
        }
    }

    fn read_eq_gains(&self) -> [f32; 10] {
        std::array::from_fn(|i| f32::from_bits(self.eq_gains_bits[i].load(Ordering::Relaxed)))
    }

    fn set_fft(&self, bands: &[f32; FFT_BANDS]) {
        for (dst, &val) in self.fft_bits.iter().zip(bands.iter()) {
            dst.store(val.to_bits(), Ordering::Relaxed);
        }
    }

    fn read_fft(&self) -> [f32; FFT_BANDS] {
        std::array::from_fn(|i| f32::from_bits(self.fft_bits[i].load(Ordering::Relaxed)))
    }
}

pub struct AudioEngine {
    shared: Arc<SharedState>,
    worker: Option<JoinHandle<()>>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(SharedState::new()),
            worker: None,
        }
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_eco(&self, eco: bool) {
        self.shared.eco.store(eco, Ordering::Relaxed);
    }

    /// Selects a named `cpal` output device for subsequent playback (`None` = OS default).
    pub fn set_output_device(&self, name: Option<String>) {
        if let Ok(mut guard) = self.shared.output_device.lock() {
            *guard = name.filter(|n| !n.is_empty());
        }
    }

    /// Lists available audio output device names on the default host.
    pub fn list_output_devices() -> Vec<String> {
        use cpal::traits::{DeviceTrait, HostTrait};
        let host = cpal::default_host();
        let Ok(devices) = host.output_devices() else {
            return Vec::new();
        };
        devices.filter_map(|d| d.name().ok()).collect()
    }

    pub fn set_eq_preset(&self, preset: EqPreset) {
        if preset != EqPreset::Custom {
            self.set_eq_gains(preset.gains_db());
        }
    }

    pub fn set_eq_gains(&self, gains_db: [f32; 10]) {
        for (dst, &g) in self.shared.eq_gains_bits.iter().zip(gains_db.iter()) {
            let clamped = if g.is_finite() {
                g.clamp(-12.0, 12.0)
            } else {
                0.0
            };
            dst.store(clamped.to_bits(), Ordering::Relaxed);
        }
        self.shared.eq_gen.fetch_add(1, Ordering::Release);
    }

    pub fn pause(&self) {
        self.shared.playing.store(false, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        self.shared.playing.store(true, Ordering::Relaxed);
    }

    pub fn seek(&self, ratio: f32) {
        let clamped = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dur_ms = self.shared.duration_ms.load(Ordering::Relaxed);
        if dur_ms > 0 {
            let target_ms = (dur_ms as f64 * clamped as f64).round() as u32;
            self.shared.position_ms.store(target_ms, Ordering::Relaxed);
        }
        // Flush stale audio samples immediately so seeking feels instant while the new segment loads.
        self.shared.flush_gen.fetch_add(1, Ordering::Release);
        self.shared
            .seek_ratio_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
        self.shared.seek_pending.store(true, Ordering::Release);
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.playing.store(false, Ordering::Relaxed);
        self.shared.finished.store(false, Ordering::Relaxed);
        self.shared.seek_pending.store(false, Ordering::Relaxed);
        self.shared.is_preview.store(false, Ordering::Relaxed);
        if let Ok(mut guard) = self.shared.pending_swap.lock() {
            *guard = None;
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }

    /// Starts decoding a prefetched track head immediately; call `swap_source` once full bytes arrive.
    pub fn play_preview_bytes(
        &mut self,
        bytes: Vec<u8>,
        ext_hint: Option<&str>,
    ) -> crate::Result<()> {
        self.start_bytes(bytes, ext_hint, true, 0)
    }

    /// Starts decoding a prefetched track head while preserving real track duration on the scrubber.
    pub fn play_preview_bytes_with_duration(
        &mut self,
        bytes: Vec<u8>,
        ext_hint: Option<&str>,
        fallback_duration_ms: u32,
    ) -> crate::Result<()> {
        self.start_bytes(bytes, ext_hint, true, fallback_duration_ms)
    }

    /// Seamlessly replaces the active source (e.g. prefetched head -> full track) preserving playback offset.
    pub fn swap_source(&self, bytes: Vec<u8>, ext_hint: Option<&str>) {
        if let Ok(mut guard) = self.shared.pending_swap.lock() {
            *guard = Some((bytes, ext_hint.map(str::to_owned)));
        }
        self.shared.is_preview.store(false, Ordering::Release);
    }

    pub fn is_preview(&self) -> bool {
        self.shared.is_preview.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        AudioSnapshot {
            playing: self.shared.playing.load(Ordering::Relaxed),
            finished: self.shared.finished.load(Ordering::Relaxed),
            position_secs: self.shared.position_ms.load(Ordering::Relaxed) as f32 / 1000.0,
            duration_secs: self.shared.duration_ms.load(Ordering::Relaxed) as f32 / 1000.0,
            fft_bands: if self.shared.eco.load(Ordering::Relaxed) {
                [0.0; FFT_BANDS]
            } else {
                self.shared.read_fft()
            },
        }
    }

    /// Clears the natural-EOF latch after the caller handles auto-advance.
    pub fn take_finished(&self) -> bool {
        self.shared.finished.swap(false, Ordering::AcqRel)
    }

    /// Returns and clears the last audio decode / device error, if any.
    pub fn take_error(&self) -> Option<String> {
        self.shared.last_error.lock().ok()?.take()
    }

    /// Starts decoding and playing encoded audio bytes (MP3, AAC/fMP4, Ogg/Vorbis, FLAC, WAV).
    pub fn play_bytes(&mut self, bytes: Vec<u8>, ext_hint: Option<&str>) -> crate::Result<()> {
        self.start_bytes(bytes, ext_hint, false, 0)
    }

    /// Starts playing encoded bytes with a metadata fallback duration (essential for fMP4 HLS).
    pub fn play_bytes_with_duration(
        &mut self,
        bytes: Vec<u8>,
        ext_hint: Option<&str>,
        fallback_duration_ms: u32,
    ) -> crate::Result<()> {
        self.start_bytes(bytes, ext_hint, false, fallback_duration_ms)
    }

    /// Plays an HLS track segment-by-segment in constant `O(1)` RAM with zero SSD writes.
    pub fn play_segmented_hls(
        &mut self,
        stream: HlsSegmentStream,
        ext_hint: Option<&str>,
    ) -> crate::Result<()> {
        self.stop();
        self.shared.stop.store(false, Ordering::Relaxed);
        self.shared.finished.store(false, Ordering::Relaxed);
        self.shared.playing.store(true, Ordering::Relaxed);
        self.shared.is_preview.store(false, Ordering::Release);
        self.shared.position_ms.store(0, Ordering::Relaxed);
        self.shared
            .duration_ms
            .store(stream.duration_ms, Ordering::Relaxed);
        let _ = self.take_error();

        let shared = Arc::clone(&self.shared);
        let hint_owned = ext_hint.map(str::to_owned);
        let worker = thread::Builder::new()
            .name("rustcloud-audio".to_owned())
            .spawn(move || {
                if let Err(err) =
                    run_segmented_playback(stream, hint_owned.as_deref(), Arc::clone(&shared))
                {
                    shared.playing.store(false, Ordering::Relaxed);
                    shared.set_error(err.to_string());
                }
            })
            .map_err(|e| AudioError::Device(e.to_string()))?;

        self.worker = Some(worker);
        Ok(())
    }

    fn start_bytes(
        &mut self,
        bytes: Vec<u8>,
        ext_hint: Option<&str>,
        is_preview: bool,
        fallback_duration_ms: u32,
    ) -> crate::Result<()> {
        self.stop();
        self.shared.stop.store(false, Ordering::Relaxed);
        self.shared.finished.store(false, Ordering::Relaxed);
        self.shared.playing.store(true, Ordering::Relaxed);
        self.shared.is_preview.store(is_preview, Ordering::Release);
        self.shared.position_ms.store(0, Ordering::Relaxed);
        self.shared
            .duration_ms
            .store(fallback_duration_ms, Ordering::Relaxed);
        let _ = self.take_error();

        let shared = Arc::clone(&self.shared);
        let hint_owned = ext_hint.map(str::to_owned);
        let worker = thread::Builder::new()
            .name("rustcloud-audio".to_owned())
            .spawn(move || {
                if let Err(err) = run_playback(
                    bytes,
                    hint_owned.as_deref(),
                    fallback_duration_ms,
                    Arc::clone(&shared),
                ) {
                    shared.playing.store(false, Ordering::Relaxed);
                    shared.set_error(err.to_string());
                }
            })
            .map_err(|e| AudioError::Device(e.to_string()))?;

        self.worker = Some(worker);
        Ok(())
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Decodes encoded media bytes into interleaved stereo `f32` PCM + sample rate (testable headless).
pub fn decode_to_pcm(bytes: Vec<u8>, ext_hint: Option<&str>) -> crate::Result<(Vec<f32>, u32)> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| AudioError::Decode(e.to_string()))?;

    let mut format = probed.format;
    let track = format.default_track().ok_or(AudioError::NoTrack)?;
    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| AudioError::Decode(e.to_string()))?;

    let mut pcm = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => break,
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let buf = sample_buf
            .get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        if channels == 1 {
            for &s in samples {
                pcm.push(s);
                pcm.push(s);
            }
        } else {
            for frame in samples.chunks_exact(channels) {
                pcm.push(frame[0]);
                pcm.push(frame[1]);
            }
        }
    }
    Ok((pcm, sample_rate))
}

/// Pull-based HLS segment stream for constant-RAM, zero-SSD-wear playback of tracks of any length.
pub struct HlsSegmentStream {
    pub init_bytes: Option<Vec<u8>>,
    pub total_segments: usize,
    pub duration_ms: u32,
    /// Exact per-segment durations parsed from `#EXTINF:` (empty falls back to uniform estimate).
    pub segment_durations_ms: Vec<u32>,
    pub fetch: Box<dyn FnMut(usize) -> Option<Vec<u8>> + Send>,
}

/// Packet-by-packet streaming decoder: keeps ~1 packet + 200 ms ring buffer in RAM even on
/// multi-hour mixes instead of decoding the entire track into gigabytes of PCM upfront.
struct PacketDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    src_rate: u32,
    dst_rate: u32,
    duration_ms: u32,
    sample_buf: Option<SampleBuffer<f32>>,
    raw_pcm: Vec<f32>,
    out_pcm: Vec<f32>,
    out_pos: usize,
    resamp_frac: f64,
    frames_emitted: u64,
}

impl PacketDecoder {
    fn open(
        bytes: Vec<u8>,
        ext_hint: Option<&str>,
        dst_rate: u32,
        fallback_duration_ms: u32,
    ) -> crate::Result<Self> {
        let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = ext_hint {
            hint.with_extension(ext);
        }
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| AudioError::Decode(e.to_string()))?;

        let format = probed.format;
        let track = format.default_track().ok_or(AudioError::NoTrack)?;
        let track_id = track.id;
        let src_rate = track.codec_params.sample_rate.unwrap_or(44_100).max(1);
        let header_ms = track
            .codec_params
            .n_frames
            .map(|n| ((n as f64 / src_rate as f64) * 1000.0).round() as u32)
            .unwrap_or(0);
        // Fragmented MP4 HLS (`init.mp4`) has `n_frames = None` — fall back to API metadata duration.
        let duration_ms = if header_ms > 500 {
            header_ms
        } else {
            fallback_duration_ms
        };
        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|e| AudioError::Decode(e.to_string()))?;

        Ok(Self {
            format,
            decoder,
            track_id,
            src_rate,
            dst_rate: dst_rate.max(8_000),
            duration_ms,
            sample_buf: None,
            raw_pcm: Vec::with_capacity(4096),
            out_pcm: Vec::with_capacity(4096),
            out_pos: 0,
            resamp_frac: 0.0,
            frames_emitted: 0,
        })
    }

    fn fill_next_packet(&mut self) -> bool {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return false;
                }
                Err(SymphoniaError::ResetRequired) => return false,
                Err(_) => return false,
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let Ok(decoded) = self.decoder.decode(&packet) else {
                continue;
            };
            let spec = *decoded.spec();
            let channels = spec.channels.count().max(1);
            let buf = self
                .sample_buf
                .get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
            buf.copy_interleaved_ref(decoded);
            let samples = buf.samples();
            self.raw_pcm.clear();
            if channels == 1 {
                for &s in samples {
                    self.raw_pcm.push(s);
                    self.raw_pcm.push(s);
                }
            } else {
                for frame in samples.chunks_exact(channels) {
                    self.raw_pcm.push(frame[0]);
                    self.raw_pcm.push(frame[1]);
                }
            }
            let src_frames = self.raw_pcm.len() / 2;
            if src_frames == 0 {
                continue;
            }
            self.out_pcm.clear();
            if self.src_rate == self.dst_rate {
                self.out_pcm.extend_from_slice(&self.raw_pcm);
            } else {
                // Continuous fractional phase across packets keeps resampling click-free.
                let step = self.src_rate as f64 / self.dst_rate as f64;
                let mut pos = self.resamp_frac;
                while pos < src_frames as f64 {
                    let idx = (pos as usize).min(src_frames - 1);
                    let next = (idx + 1).min(src_frames - 1);
                    let frac = (pos - idx as f64) as f32;
                    let l = self.raw_pcm[idx * 2] * (1.0 - frac) + self.raw_pcm[next * 2] * frac;
                    let r = self.raw_pcm[idx * 2 + 1] * (1.0 - frac)
                        + self.raw_pcm[next * 2 + 1] * frac;
                    self.out_pcm.push(l);
                    self.out_pcm.push(r);
                    pos += step;
                }
                self.resamp_frac = pos - src_frames as f64;
            }
            self.out_pos = 0;
            if !self.out_pcm.is_empty() {
                return true;
            }
        }
    }

    fn next_stereo_pair(&mut self) -> Option<(f32, f32)> {
        if self.out_pos + 1 >= self.out_pcm.len() && !self.fill_next_packet() {
            return None;
        }
        let l = self.out_pcm[self.out_pos];
        let r = self.out_pcm[self.out_pos + 1];
        self.out_pos += 2;
        self.frames_emitted += 1;
        Some((l, r))
    }

    fn position_ms(&self) -> u32 {
        ((self.frames_emitted as f64 / self.dst_rate as f64) * 1000.0).round() as u32
    }

    fn seek_ms(&mut self, target_ms: u32) -> u32 {
        let secs = target_ms as f64 / 1000.0;
        let _ = self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time::from(secs),
                track_id: Some(self.track_id),
            },
        );
        self.decoder.reset();
        self.out_pcm.clear();
        self.out_pos = 0;
        self.resamp_frac = 0.0;
        self.frames_emitted = (secs * self.dst_rate as f64).round() as u64;
        target_ms
    }

    fn seek_ratio(&mut self, ratio: f32) -> u32 {
        if self.duration_ms == 0 {
            return 0;
        }
        let clamped = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let target_ms = (self.duration_ms as f64 * clamped as f64).round() as u32;
        self.seek_ms(target_ms)
    }
}

fn open_output_stream(
    shared: &Arc<SharedState>,
) -> crate::Result<(cpal::Stream, rtrb::Producer<f32>, f32)> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let (prod, mut cons) = RingBuffer::<f32>::new(RING_CAPACITY_SAMPLES);
    let host = cpal::default_host();
    let preferred_name = shared.output_device.lock().ok().and_then(|g| g.clone());
    let device = preferred_name
        .as_deref()
        .and_then(|target| {
            host.output_devices()
                .ok()?
                .find(|d| d.name().ok().as_deref() == Some(target))
        })
        .or_else(|| host.default_output_device())
        .ok_or_else(|| AudioError::Device("no output device".to_owned()))?;
    let config = device
        .default_output_config()
        .map_err(|e| AudioError::Device(e.to_string()))?;
    let out_rate = config.sample_rate().0 as f32;
    let out_channels = config.channels() as usize;

    let cb_shared = Arc::clone(shared);
    let mut eq = EqBank::new(EqPreset::Flat, out_rate);
    let mut last_gen = 0u32;
    let mut last_flush = 0u32;
    let seek_ramp_len = (out_rate * 0.008).max(64.0);
    // Smooth 420ms fade-in on track transitions so switching songs never starts abruptly.
    let start_ramp_len = (out_rate * 0.42).max(1024.0);
    let mut active_ramp_len: f32 = start_ramp_len;
    let mut fade_in_left: f32 = start_ramp_len;

    let stream = device
        .build_output_stream(
            &config.into(),
            move |data: &mut [f32], _| {
                if !cb_shared.playing.load(Ordering::Relaxed)
                    || cb_shared.stop.load(Ordering::Relaxed)
                {
                    data.fill(0.0);
                    return;
                }
                let flush_ver = cb_shared.flush_gen.load(Ordering::Acquire);
                if flush_ver != last_flush {
                    last_flush = flush_ver;
                    while cons.pop().is_ok() {}
                    active_ramp_len = seek_ramp_len;
                    fade_in_left = seek_ramp_len;
                }
                let eq_ver = cb_shared.eq_gen.load(Ordering::Acquire);
                if eq_ver != last_gen {
                    last_gen = eq_ver;
                    eq.set_gains(cb_shared.read_eq_gains(), out_rate);
                }
                let vol = f32::from_bits(cb_shared.volume_bits.load(Ordering::Relaxed));
                for frame in data.chunks_mut(out_channels) {
                    let l = cons.pop().unwrap_or(0.0);
                    let r = cons.pop().unwrap_or(l);
                    let gain = if fade_in_left > 0.0 {
                        let t = 1.0 - (fade_in_left / active_ramp_len);
                        fade_in_left = (fade_in_left - 1.0).max(0.0);
                        // Equal-power sine curve for silky track fade-in.
                        (t * std::f32::consts::FRAC_PI_2).sin() * vol
                    } else {
                        vol
                    };
                    let out_l = soft_limit(eq.process_sample(l, 0) * gain);
                    let out_r = soft_limit(eq.process_sample(r, 1) * gain);
                    if let Some(ch0) = frame.get_mut(0) {
                        *ch0 = out_l;
                    }
                    if let Some(ch1) = frame.get_mut(1) {
                        *ch1 = out_r;
                    }
                }
            },
            |_| {},
            None,
        )
        .map_err(|e| AudioError::Device(e.to_string()))?;

    stream
        .play()
        .map_err(|e| AudioError::Device(e.to_string()))?;
    Ok((stream, prod, out_rate))
}

fn concat_init_and_seg(init: Option<&[u8]>, seg: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(init.map_or(0, |b| b.len()) + seg.len());
    if let Some(head) = init {
        out.extend_from_slice(head);
    }
    out.extend_from_slice(seg);
    out
}

fn run_segmented_playback(
    mut hls: HlsSegmentStream,
    ext_hint: Option<&str>,
    shared: Arc<SharedState>,
) -> crate::Result<()> {
    if hls.total_segments == 0 {
        return Err(AudioError::NoTrack);
    }
    let (_stream, mut prod, out_rate) = open_output_stream(&shared)?;
    let target_rate = out_rate.round().max(8_000.0) as u32;
    let total_segs = hls.total_segments;
    let mut seg_offsets: Vec<u32> = Vec::with_capacity(total_segs + 1);
    let has_exact_offsets = hls.segment_durations_ms.len() == total_segs
        && hls.segment_durations_ms.iter().all(|&d| d > 0);
    let total_dur_ms = if has_exact_offsets {
        let mut acc = 0u32;
        seg_offsets.push(0);
        for &d in &hls.segment_durations_ms {
            acc = acc.saturating_add(d);
            seg_offsets.push(acc);
        }
        acc.max(1_000)
    } else {
        seg_offsets.push(0);
        hls.duration_ms.max(1_000)
    };
    shared.duration_ms.store(total_dur_ms, Ordering::Relaxed);

    let mut seg_idx = 0usize;
    let mut seg_base_ms = 0u32;
    let mut pos_anchor_ms = 0u32;
    let mut open_seg = |idx: usize| -> Option<PacketDecoder> {
        let seg = (hls.fetch)(idx)?;
        let chunk = concat_init_and_seg(hls.init_bytes.as_deref(), &seg);
        PacketDecoder::open(chunk, ext_hint, target_rate, 0).ok()
    };

    let mut streamer = open_seg(seg_idx)
        .ok_or_else(|| AudioError::Decode("failed to open first HLS segment".to_owned()))?;
    let mut frames_since_anchor = 0u64;
    let mut analyzer = SpectrumAnalyzer::new();
    let mut ring_win = [0.0f32; FFT_SIZE];
    let mut ring_pos = 0usize;
    let mut hop_acc = 0usize;
    let mut ordered_win = [0.0f32; FFT_SIZE];

    while !shared.stop.load(Ordering::Relaxed) {
        if shared.seek_pending.swap(false, Ordering::AcqRel) {
            let ratio = f32::from_bits(shared.seek_ratio_bits.load(Ordering::Relaxed));
            if ratio.is_finite() && ratio >= 0.995 {
                shared.flush_gen.fetch_add(1, Ordering::Release);
                shared.position_ms.store(total_dur_ms, Ordering::Relaxed);
                break;
            }
            let target_ms = clamp_hls_seek_target_ms(ratio, total_dur_ms);
            let (mut target_idx, mut seg_est, rem_ms) =
                resolve_hls_seek_target(&seg_offsets, total_segs, total_dur_ms, ratio);
            shared.position_ms.store(target_ms, Ordering::Relaxed);
            if let Some(mut next_dec) = open_seg(target_idx) {
                // Sample-exact skip across segment boundaries so seeking near the end never
                // snaps back to the start of an 8-10s HLS segment.
                let mut remaining_frames =
                    ((rem_ms as f64 / 1000.0) * target_rate as f64).round() as u64;
                let mut skipped_in_seg = 0u64;
                let mut landed_tail = false;
                while remaining_frames > 0 {
                    if next_dec.next_stereo_pair().is_some() {
                        remaining_frames -= 1;
                        skipped_in_seg += 1;
                    } else if target_idx + 1 < total_segs {
                        let seg_len =
                            ((skipped_in_seg as f64 / target_rate as f64) * 1000.0).round() as u32;
                        seg_est = seg_est.saturating_add(seg_len.max(next_dec.duration_ms));
                        target_idx += 1;
                        skipped_in_seg = 0;
                        if seg_offsets.len() == target_idx {
                            seg_offsets.push(seg_est);
                        }
                        match open_seg(target_idx) {
                            Some(d) => next_dec = d,
                            None => break,
                        }
                    } else {
                        // Final segment ended before remaining_frames: reopen it and skip to ~250 ms
                        // before its actual end instead of resetting to frame 0 (-8..-10s snap-back).
                        let tail_skip = hls_tail_skip_frames(skipped_in_seg, target_rate);
                        if let Some(mut reopened) = open_seg(target_idx) {
                            let mut actual = 0u64;
                            for _ in 0..tail_skip {
                                if reopened.next_stereo_pair().is_none() {
                                    break;
                                }
                                actual += 1;
                            }
                            next_dec = reopened;
                            skipped_in_seg = actual;
                            landed_tail = true;
                        }
                        break;
                    }
                }
                let actual_skip_ms =
                    ((skipped_in_seg as f64 / target_rate as f64) * 1000.0).round() as u32;
                let actual_pos_ms = if landed_tail {
                    total_dur_ms.saturating_sub(250)
                } else {
                    seg_est.saturating_add(actual_skip_ms).min(total_dur_ms)
                };
                seg_idx = target_idx;
                seg_base_ms = seg_est;
                pos_anchor_ms = actual_pos_ms;
                frames_since_anchor = 0;
                streamer = next_dec;
                shared.flush_gen.fetch_add(1, Ordering::Release);
                ring_win.fill(0.0);
                ring_pos = 0;
                hop_acc = 0;
                shared.position_ms.store(actual_pos_ms, Ordering::Relaxed);
            }
            continue;
        }
        if !shared.playing.load(Ordering::Relaxed) {
            thread::sleep(std::time::Duration::from_millis(12));
            continue;
        }
        if prod.slots() >= 2 {
            let pair = match streamer.next_stereo_pair() {
                Some(p) => p,
                None => {
                    let seg_len = streamer.position_ms().max(streamer.duration_ms);
                    seg_base_ms = seg_base_ms.saturating_add(seg_len);
                    seg_idx += 1;
                    if seg_offsets.len() == seg_idx {
                        seg_offsets.push(seg_base_ms);
                    }
                    if seg_idx >= total_segs {
                        break;
                    }
                    let Some(next_dec) = open_seg(seg_idx) else {
                        break;
                    };
                    streamer = next_dec;
                    match streamer.next_stereo_pair() {
                        Some(p) => p,
                        None => break,
                    }
                }
            };
            let (l, r) = pair;
            let _ = prod.push(l);
            let _ = prod.push(r);
            frames_since_anchor += 1;

            if !shared.eco.load(Ordering::Relaxed) {
                ring_win[ring_pos] = (l + r) * 0.5;
                ring_pos = (ring_pos + 1) % FFT_SIZE;
                hop_acc += 1;
                if hop_acc >= FFT_HOP {
                    hop_acc = 0;
                    for (k, slot) in ordered_win.iter_mut().enumerate() {
                        *slot = ring_win[(ring_pos + k) % FFT_SIZE];
                    }
                    shared.set_fft(analyzer.analyze(&ordered_win));
                }
            }
            let elapsed_ms = ((frames_since_anchor as f64 / target_rate as f64) * 1000.0) as u32;
            let buffered_frames = RING_CAPACITY_SAMPLES.saturating_sub(prod.slots()) / 2;
            let buffered_ms =
                ((buffered_frames as f64 / target_rate as f64) * 1000.0).round() as u32;
            let pos = pos_anchor_ms
                .saturating_add(elapsed_ms)
                .saturating_sub(buffered_ms)
                .min(total_dur_ms);
            shared.position_ms.store(pos, Ordering::Relaxed);
        } else {
            thread::sleep(std::time::Duration::from_millis(12));
        }
    }

    // Drain remaining ring-buffer audio so the track never cuts off early.
    while !shared.stop.load(Ordering::Relaxed)
        && shared.playing.load(Ordering::Relaxed)
        && prod.slots() + 2 < RING_CAPACITY_SAMPLES
    {
        let buffered_frames = RING_CAPACITY_SAMPLES.saturating_sub(prod.slots()) / 2;
        let buffered_ms = ((buffered_frames as f64 / target_rate as f64) * 1000.0).round() as u32;
        shared
            .position_ms
            .store(total_dur_ms.saturating_sub(buffered_ms), Ordering::Relaxed);
        thread::sleep(std::time::Duration::from_millis(12));
    }
    if !shared.stop.load(Ordering::Relaxed) {
        shared.position_ms.store(total_dur_ms, Ordering::Relaxed);
        shared.finished.store(true, Ordering::Release);
    }
    shared.playing.store(false, Ordering::Relaxed);
    Ok(())
}

fn run_playback(
    bytes: Vec<u8>,
    ext_hint: Option<&str>,
    fallback_duration_ms: u32,
    shared: Arc<SharedState>,
) -> crate::Result<()> {
    let (_stream, mut prod, out_rate) = open_output_stream(&shared)?;
    let target_rate = out_rate.round().max(8_000.0) as u32;
    let mut streamer = PacketDecoder::open(bytes, ext_hint, target_rate, fallback_duration_ms)?;
    if streamer.duration_ms > 0 {
        shared
            .duration_ms
            .store(streamer.duration_ms, Ordering::Relaxed);
    }

    let mut analyzer = SpectrumAnalyzer::new();
    let mut ring_win = [0.0f32; FFT_SIZE];
    let mut ring_pos = 0usize;
    let mut hop_acc = 0usize;
    let mut ordered_win = [0.0f32; FFT_SIZE];

    while !shared.stop.load(Ordering::Relaxed) {
        // Seamless head-to-full swap preserving playback offset without full-track decode.
        let swapped = shared.pending_swap.lock().ok().and_then(|mut g| g.take());
        if let Some((new_bytes, new_ext)) = swapped
            && let Ok(mut next_streamer) = PacketDecoder::open(
                new_bytes,
                new_ext.as_deref(),
                target_rate,
                fallback_duration_ms,
            )
        {
            let cur_ms = streamer.position_ms();
            if cur_ms > 0 {
                next_streamer.seek_ms(cur_ms);
            }
            if next_streamer.duration_ms > 0 {
                shared
                    .duration_ms
                    .store(next_streamer.duration_ms, Ordering::Relaxed);
            }
            streamer = next_streamer;
        }
        if shared.seek_pending.swap(false, Ordering::AcqRel) {
            let ratio = f32::from_bits(shared.seek_ratio_bits.load(Ordering::Relaxed));
            let pos_ms = streamer.seek_ratio(ratio);
            shared.flush_gen.fetch_add(1, Ordering::Release);
            ring_win.fill(0.0);
            ring_pos = 0;
            hop_acc = 0;
            shared.position_ms.store(pos_ms, Ordering::Relaxed);
            continue;
        }
        if !shared.playing.load(Ordering::Relaxed) {
            thread::sleep(std::time::Duration::from_millis(12));
            continue;
        }
        if prod.slots() >= 2 {
            let Some((l, r)) = streamer.next_stereo_pair() else {
                if shared.is_preview.load(Ordering::Acquire) {
                    thread::sleep(std::time::Duration::from_millis(12));
                    continue;
                }
                break;
            };
            let _ = prod.push(l);
            let _ = prod.push(r);

            if !shared.eco.load(Ordering::Relaxed) {
                ring_win[ring_pos] = (l + r) * 0.5;
                ring_pos = (ring_pos + 1) % FFT_SIZE;
                hop_acc += 1;
                if hop_acc >= FFT_HOP {
                    hop_acc = 0;
                    for (k, slot) in ordered_win.iter_mut().enumerate() {
                        *slot = ring_win[(ring_pos + k) % FFT_SIZE];
                    }
                    shared.set_fft(analyzer.analyze(&ordered_win));
                }
            }
            let buffered_frames = RING_CAPACITY_SAMPLES.saturating_sub(prod.slots()) / 2;
            let buffered_ms =
                ((buffered_frames as f64 / target_rate as f64) * 1000.0).round() as u32;
            shared.position_ms.store(
                streamer.position_ms().saturating_sub(buffered_ms),
                Ordering::Relaxed,
            );
        } else {
            thread::sleep(std::time::Duration::from_millis(12));
        }
    }

    while !shared.stop.load(Ordering::Relaxed)
        && shared.playing.load(Ordering::Relaxed)
        && prod.slots() + 2 < RING_CAPACITY_SAMPLES
    {
        thread::sleep(std::time::Duration::from_millis(12));
    }
    if !shared.stop.load(Ordering::Relaxed) {
        shared
            .position_ms
            .store(streamer.duration_ms, Ordering::Relaxed);
        shared.finished.store(true, Ordering::Release);
    }
    shared.playing.store(false, Ordering::Relaxed);
    Ok(())
}

/// Linearly resamples interleaved stereo PCM from `src_rate` to `dst_rate` so pitch & tempo match WASAPI.
pub fn resample_stereo_linear(src: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    let src_frames = src.len() / 2;
    if src_frames < 2 || src_rate == 0 || dst_rate == 0 || src_rate == dst_rate {
        return src.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let dst_frames = ((src_frames as f64 / ratio).floor() as usize).max(1);
    let mut out = Vec::with_capacity(dst_frames * 2);
    for n in 0..dst_frames {
        let pos = n as f64 * ratio;
        let idx = (pos as usize).min(src_frames - 1);
        let next = (idx + 1).min(src_frames - 1);
        let frac = (pos - idx as f64) as f32;
        let l = src[idx * 2] * (1.0 - frac) + src[next * 2] * frac;
        let r = src[idx * 2 + 1] * (1.0 - frac) + src[next * 2 + 1] * frac;
        out.push(l);
        out.push(r);
    }
    out
}

/// Converts a normalized seek ratio (`0.0..=1.0`) to an even-aligned interleaved stereo index.
pub fn seek_sample_index(pcm_len: usize, ratio: f32) -> usize {
    let total_frames = pcm_len / 2;
    if total_frames == 0 {
        return 0;
    }
    let clamped = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let target_frame = ((total_frames - 1) as f32 * clamped).round() as usize;
    target_frame.min(total_frames - 1) * 2
}

/// Maps seek ratio to target ms while keeping sub-EOF seeks at least 250 ms before track end.
pub fn clamp_hls_seek_target_ms(ratio: f32, total_dur_ms: u32) -> u32 {
    if !ratio.is_finite() || total_dur_ms == 0 {
        return 0;
    }
    let clamped = ratio.clamp(0.0, 1.0);
    let raw = (clamped as f64 * total_dur_ms as f64).round() as u32;
    if clamped < 0.995 {
        raw.min(total_dur_ms.saturating_sub(250))
    } else {
        total_dur_ms
    }
}

/// Frames to skip when seeking past the real EOF of the final HLS segment (~250 ms tail).
pub fn hls_tail_skip_frames(seg_len_frames: u64, sample_rate: u32) -> u64 {
    seg_len_frames.saturating_sub((sample_rate / 4) as u64)
}

/// Resolves `(segment_idx, segment_start_ms, offset_in_segment_ms)` using exact `#EXTINF`
/// cumulative offsets when available, or uniform estimation otherwise.
pub fn resolve_hls_seek_target(
    seg_offsets: &[u32],
    total_segs: usize,
    total_dur_ms: u32,
    ratio: f32,
) -> (usize, u32, u32) {
    let target_ms = clamp_hls_seek_target_ms(ratio, total_dur_ms);
    if total_segs == 0 {
        return (0, 0, 0);
    }
    let est = |idx: usize| -> u32 {
        ((idx as f64 / total_segs.max(1) as f64) * total_dur_ms as f64).round() as u32
    };
    let idx = if seg_offsets.len() > 1
        && let Some(&last_known) = seg_offsets.last()
        && target_ms <= last_known
    {
        seg_offsets
            .partition_point(|&off| off <= target_ms)
            .saturating_sub(1)
            .min(total_segs - 1)
    } else {
        let clamped = (target_ms as f32 / total_dur_ms.max(1) as f32).clamp(0.0, 1.0);
        ((clamped * total_segs as f32).floor() as usize).min(total_segs - 1)
    };
    let seg_start = seg_offsets.get(idx).copied().unwrap_or_else(|| est(idx));
    (idx, seg_start, target_ms.saturating_sub(seg_start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_sine_wav(sample_rate: u32, frames: usize, freq_hz: f32) -> Vec<u8> {
        let data_len = (frames * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * freq_hz * i as f32 / sample_rate as f32).sin();
            out.extend_from_slice(&((s * 16_000.0) as i16).to_le_bytes());
        }
        out
    }

    #[test]
    fn decodes_wav_to_interleaved_stereo_pcm() {
        let wav = make_sine_wav(44_100, 1024, 440.0);
        let (pcm, sr) = decode_to_pcm(wav, Some("wav")).expect("decode wav");
        assert_eq!(sr, 44_100);
        assert_eq!(pcm.len(), 2048);
        assert!(pcm.iter().any(|&s| s.abs() > 0.2));
    }

    #[test]
    fn lock_free_ring_buffer_preserves_sample_order() {
        let (mut prod, mut cons) = RingBuffer::<f32>::new(4);
        assert!(prod.push(0.25).is_ok());
        assert!(prod.push(0.5).is_ok());
        assert_eq!(cons.pop().ok(), Some(0.25));
        assert_eq!(cons.pop().ok(), Some(0.5));
        assert!(cons.pop().is_err());
    }

    #[test]
    fn seek_sample_index_clamps_and_aligns_stereo_frames() {
        assert_eq!(seek_sample_index(0, 0.5), 0);
        assert_eq!(seek_sample_index(200, -1.0), 0);
        assert_eq!(seek_sample_index(200, f32::NAN), 0);
        assert_eq!(seek_sample_index(200, 1.5), 198);
        let mid = seek_sample_index(200, 0.5);
        assert_eq!(mid % 2, 0);
        assert!((98..=100).contains(&mid));
    }

    #[test]
    fn resample_stereo_linear_adjusts_44100_to_48000_length() {
        let src: Vec<f32> = (0..882).map(|i| (i as f32 * 0.05).sin()).collect();
        let out = resample_stereo_linear(&src, 44_100, 48_000);
        let frames = out.len() / 2;
        assert!((frames as i32 - 480).abs() <= 1, "got {frames} frames");
    }

    #[test]
    fn packet_decoder_streams_and_seeks_without_full_buffer() {
        let wav = make_sine_wav(44_100, 44_100, 440.0);
        let mut dec = PacketDecoder::open(wav, Some("wav"), 48_000, 0).expect("open stream");
        assert!((dec.duration_ms as i32 - 1000).abs() <= 5);
        let mut count = 0usize;
        while count < 240 && dec.next_stereo_pair().is_some() {
            count += 1;
        }
        assert_eq!(count, 240);
        let pos = dec.seek_ratio(0.5);
        assert!((pos as i32 - 500).abs() <= 5);
        assert!(dec.next_stereo_pair().is_some());
    }

    #[test]
    fn packet_decoder_uses_fallback_duration_when_header_missing() {
        let wav = make_sine_wav(44_100, 4_410, 440.0);
        let dec = PacketDecoder::open(wav, Some("wav"), 48_000, 123_000).expect("open stream");
        // Header is ~100 ms (< 500 ms threshold), so metadata duration (123 s) takes over cleanly.
        assert_eq!(dec.duration_ms, 123_000);
    }

    #[test]
    fn clamp_hls_seek_target_ms_avoids_premature_eof() {
        assert_eq!(clamp_hls_seek_target_ms(f32::NAN, 10_000), 0);
        assert_eq!(clamp_hls_seek_target_ms(0.99, 10_000), 9_750);
        assert_eq!(clamp_hls_seek_target_ms(0.999, 10_000), 10_000);
        assert_eq!(clamp_hls_seek_target_ms(0.5, 10_000), 5_000);
        assert_eq!(hls_tail_skip_frames(480_000, 48_000), 468_000);
        assert_eq!(hls_tail_skip_frames(5_000, 48_000), 0);
    }

    #[test]
    fn resolve_hls_seek_target_exact_on_variable_soundcloud_segments() {
        // Real SoundCloud layout: eight 10 s segments + one 3 s tail segment (total 83 s).
        let offsets = [
            0, 10_000, 20_000, 30_000, 40_000, 50_000, 60_000, 70_000, 80_000, 83_000,
        ];
        let total_dur = 83_000;
        let (idx, start, rem) = resolve_hls_seek_target(&offsets, 9, total_dur, 0.90);
        assert_eq!((idx, start), (7, 70_000));
        assert_eq!(start + rem, 74_700);
        let (idx2, start2, rem2) = resolve_hls_seek_target(&offsets, 9, total_dur, 0.98);
        assert_eq!((idx2, start2), (8, 80_000));
        assert!((start2 + rem2).abs_diff(81_340) <= 2);
        let (idx3, start3, rem3) = resolve_hls_seek_target(&offsets, 9, total_dur, 0.99);
        assert_eq!((idx3, start3), (8, 80_000));
        assert_eq!(start3 + rem3, 82_170);
    }
}

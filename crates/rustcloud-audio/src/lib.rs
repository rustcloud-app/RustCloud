//! Lock-free audio decoding (`symphonia`), WASAPI/platform output (`cpal`),
//! 10-band biquad EQ, RMS normalization + soft limiter, and Hann-windowed FFT (`rustfft`).

#![forbid(unsafe_code)]

mod dsp;
mod engine;
mod fft;

pub use dsp::{EQ_BAND_FREQS, EqBank, EqPreset, normalize_gain, soft_limit};
pub use engine::{
    AudioEngine, AudioError, AudioSnapshot, HlsSegmentStream, decode_to_pcm,
    resample_stereo_linear, seek_sample_index,
};
pub use fft::{FFT_BANDS, FFT_SIZE, SpectrumAnalyzer};

pub type Result<T> = std::result::Result<T, AudioError>;

//! Hann-windowed FFT analyzer mapping raw PCM to smoothed logarithmic bands.

use std::f32::consts::PI;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

pub const FFT_SIZE: usize = 1024;
pub const FFT_BANDS: usize = 64;

pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    window: [f32; FFT_SIZE],
    buf: Vec<Complex<f32>>,
    bands: [f32; FFT_BANDS],
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let mut window = [0.0f32; FFT_SIZE];
        for (i, slot) in window.iter_mut().enumerate() {
            *slot = 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos());
        }
        Self {
            fft,
            window,
            buf: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            bands: [0.0; FFT_BANDS],
        }
    }

    /// Processes a mono frame of up to `FFT_SIZE` samples and updates smoothed `FFT_BANDS`.
    pub fn analyze(&mut self, mono_samples: &[f32]) -> &[f32; FFT_BANDS] {
        for (i, slot) in self.buf.iter_mut().enumerate() {
            let s = mono_samples.get(i).copied().unwrap_or(0.0);
            *slot = Complex::new(s * self.window[i], 0.0);
        }
        self.fft.process(&mut self.buf);

        let usable_bins = FFT_SIZE / 2;
        let min_bin = 1.0_f32;
        let max_bin = usable_bins as f32;

        for (b, out) in self.bands.iter_mut().enumerate() {
            let f0 = min_bin * (max_bin / min_bin).powf(b as f32 / FFT_BANDS as f32);
            let f1 = min_bin * (max_bin / min_bin).powf((b + 1) as f32 / FFT_BANDS as f32);
            let i0 = (f0 as usize).clamp(1, usable_bins - 1);
            let i1 = (f1 as usize).max(i0 + 1).min(usable_bins);

            let mut peak = 0.0f32;
            for bin in &self.buf[i0..i1] {
                peak = peak.max(bin.norm() / (FFT_SIZE as f32 * 0.25));
            }
            let db = (peak.clamp(1e-4, 4.0).log10() * 20.0 + 48.0) / 48.0;
            let level = db.clamp(0.0, 1.0);

            // Snappy attack + smooth decay calibrated for ~60 FPS updates.
            *out = if level > *out {
                *out * 0.22 + level * 0.78
            } else {
                *out * 0.86 + level * 0.14
            };
        }
        &self.bands
    }

    pub fn bands(&self) -> &[f32; FFT_BANDS] {
        &self.bands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzer_detects_tone_energy_and_keeps_bands_normalized() {
        let mut an = SpectrumAnalyzer::new();
        let sr = 48_000.0;
        let tone: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (2.0 * PI * 440.0 * i as f32 / sr).sin() * 0.8)
            .collect();
        let bands = an.analyze(&tone);
        assert!(bands.iter().all(|&v| (0.0..=1.0).contains(&v)));
        let max = bands.iter().copied().fold(0.0f32, f32::max);
        assert!(max > 0.4, "expected strong peak for 440 Hz tone, got {max}");
    }
}

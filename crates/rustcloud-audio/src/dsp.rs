//! Allocation-free 10-band biquad EQ, RMS loudness normalization, and soft limiter.

use std::f32::consts::PI;

/// Standard 10-band ISO octave center frequencies in Hz.
pub const EQ_BAND_FREQS: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];

/// Built-in equalizer presets matching `PLAN.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EqPreset {
    #[default]
    Flat,
    Bass,
    Vocal,
    Electronic,
    Club,
    LateNight,
    Custom,
}

impl EqPreset {
    pub const ALL: [EqPreset; 7] = [
        Self::Flat,
        Self::Bass,
        Self::Vocal,
        Self::Electronic,
        Self::Club,
        Self::LateNight,
        Self::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Плоский",
            Self::Bass => "Бас",
            Self::Vocal => "Вокал",
            Self::Electronic => "Электро",
            Self::Club => "Клуб",
            Self::LateNight => "Ночь",
            Self::Custom => "Свой",
        }
    }

    /// Band gains in dB (`-12.0..=+12.0`).
    pub const fn gains_db(self) -> [f32; 10] {
        match self {
            Self::Flat | Self::Custom => [0.0; 10],
            Self::Bass => [5.5, 5.0, 3.5, 1.5, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0],
            Self::Vocal => [-1.5, -1.0, 0.0, 1.5, 3.0, 3.5, 2.5, 1.0, 0.0, -0.5],
            Self::Electronic => [4.0, 3.5, 1.5, 0.0, -1.0, 0.5, 1.5, 3.0, 4.0, 3.5],
            Self::Club => [4.5, 4.0, 2.5, 0.5, -0.5, 0.5, 2.0, 2.5, 2.0, 1.5],
            Self::LateNight => [2.5, 2.0, 1.0, 0.0, -0.5, -1.0, -1.5, -2.5, -3.5, -4.0],
        }
    }
}

/// Direct Form II transposed biquad filter (no allocations on RT audio thread).
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Biquad {
    const fn bypass() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    fn set_peaking(&mut self, freq_hz: f32, sample_rate: f32, q: f32, gain_db: f32) {
        if gain_db.abs() < 0.01 || sample_rate <= 0.0 || freq_hz >= sample_rate * 0.48 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq_hz / sample_rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos_w0 = w0.cos();

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    fn process(&mut self, x: f32, ch: usize) -> f32 {
        let ch = ch.min(1);
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }
}

/// Stereo 10-band parametric EQ bank suitable for real-time audio callbacks.
#[derive(Debug, Clone)]
pub struct EqBank {
    bands: [Biquad; 10],
    preset: EqPreset,
    gains: [f32; 10],
    preamp: f32,
    bypass: bool,
}

impl Default for EqBank {
    fn default() -> Self {
        Self::new(EqPreset::Flat, 48_000.0)
    }
}

impl EqBank {
    pub fn new(preset: EqPreset, sample_rate: f32) -> Self {
        let mut bank = Self {
            bands: [Biquad::bypass(); 10],
            preset,
            gains: [0.0; 10],
            preamp: 1.0,
            bypass: true,
        };
        bank.configure(preset, sample_rate);
        bank
    }

    pub fn preset(&self) -> EqPreset {
        self.preset
    }

    pub fn gains(&self) -> [f32; 10] {
        self.gains
    }

    pub fn configure(&mut self, preset: EqPreset, sample_rate: f32) {
        self.preset = preset;
        self.set_gains(preset.gains_db(), sample_rate);
        self.preset = preset;
    }

    pub fn set_gains(&mut self, gains_db: [f32; 10], sample_rate: f32) {
        self.preset = EqPreset::Custom;
        let mut all_zero = true;
        let mut max_boost = 0.0_f32;
        for (i, (&freq, &raw_gain)) in EQ_BAND_FREQS.iter().zip(gains_db.iter()).enumerate() {
            let g = if raw_gain.is_finite() {
                raw_gain.clamp(-12.0, 12.0)
            } else {
                0.0
            };
            self.gains[i] = g;
            if g.abs() >= 0.01 {
                all_zero = false;
            }
            if g > max_boost {
                max_boost = g;
            }
            self.bands[i].set_peaking(freq, sample_rate, 1.0, g);
        }
        // Apply gentle headroom attenuation so boosted EQ bands never distort loud masters.
        self.preamp = if all_zero || max_boost <= 0.0 {
            1.0
        } else {
            10.0_f32.powf((-max_boost * 0.65) / 20.0)
        };
        self.bypass = all_zero;
    }

    #[inline]
    pub fn process_sample(&mut self, mut sample: f32, channel: usize) -> f32 {
        if self.bypass {
            return sample;
        }
        sample *= self.preamp;
        for band in &mut self.bands {
            sample = band.process(sample, channel);
        }
        sample
    }
}

/// Computes bounded linear gain to normalize a track's RMS level toward `target_rms`.
pub fn normalize_gain(measured_rms: f32, target_rms: f32) -> f32 {
    if !measured_rms.is_finite() || measured_rms <= 0.001 {
        return 1.0;
    }
    (target_rms / measured_rms).clamp(0.25, 2.5)
}

/// Smooth C¹-continuous soft-knee limiter (zero step discontinuity at ±0.85).
#[inline]
pub fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.85;
    const HEADROOM: f32 = 1.0 - KNEE;
    let abs_x = x.abs();
    if abs_x <= KNEE {
        x
    } else {
        x.signum() * (KNEE + HEADROOM * ((abs_x - KNEE) / HEADROOM).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_flat_is_exact_passthrough() {
        let mut bank = EqBank::new(EqPreset::Flat, 48_000.0);
        for s in [-0.8, -0.1, 0.0, 0.42, 0.9] {
            assert_eq!(bank.process_sample(s, 0), s);
        }
    }

    #[test]
    fn eq_bass_boosts_low_frequency_sine_over_mid() {
        let sr = 48_000.0;
        let mut low_bank = EqBank::new(EqPreset::Bass, sr);
        let mut mid_bank = EqBank::new(EqPreset::Bass, sr);
        let mut low_energy = 0.0f32;
        let mut mid_energy = 0.0f32;
        for i in 0..2048 {
            let t = i as f32 / sr;
            let low = low_bank.process_sample((2.0 * PI * 60.0 * t).sin(), 0);
            let mid = mid_bank.process_sample((2.0 * PI * 1_000.0 * t).sin(), 0);
            if i > 512 {
                low_energy += low * low;
                mid_energy += mid * mid;
            }
        }
        assert!(low_energy > mid_energy * 2.0);
    }

    #[test]
    fn eq_custom_gains_clamp_and_bypass_zero() {
        let mut bank = EqBank::new(EqPreset::Flat, 48_000.0);
        bank.set_gains(
            [24.0, -30.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            48_000.0,
        );
        assert_eq!(bank.preset(), EqPreset::Custom);
        assert_eq!(bank.gains()[0], 12.0);
        assert_eq!(bank.gains()[1], -12.0);
        bank.set_gains([0.0; 10], 48_000.0);
        assert_eq!(bank.process_sample(0.37, 0), 0.37);
    }

    #[test]
    fn normalize_gain_and_soft_limit_stay_bounded() {
        assert!((normalize_gain(0.1, 0.2) - 2.0).abs() < 0.001);
        assert_eq!(normalize_gain(0.0, 0.2), 1.0);
        assert!(normalize_gain(10.0, 0.2) >= 0.25);
        assert!(soft_limit(5.0) <= 1.0);
        assert!(soft_limit(-5.0) >= -1.0);
        assert_eq!(soft_limit(0.5), 0.5);
        // Must be strictly continuous & monotonic across the ±0.85 knee (no crushing jump!).
        let before = soft_limit(0.8499);
        let at = soft_limit(0.8500);
        let after = soft_limit(0.8501);
        assert!(before <= at && at <= after);
        assert!(
            (after - before).abs() < 0.001,
            "step discontinuity at knee!"
        );
    }
}

//! Semantic design tokens for RustCloud (OpenCode Desktop craft × SoundCloud `#FF5500`).

/// Curated built-in theme presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BuiltinTheme {
    #[default]
    SoundCloudDark,
    SoundCloudLight,
}

impl BuiltinTheme {
    pub const fn toggle(self) -> Self {
        match self {
            Self::SoundCloudDark => Self::SoundCloudLight,
            Self::SoundCloudLight => Self::SoundCloudDark,
        }
    }

    pub const fn is_dark(self) -> bool {
        matches!(self, Self::SoundCloudDark)
    }
}

/// RGBA color packed as bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self::rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (self.a as u32)
    }

    /// Relative WCAG luminance in `0.0..=1.0`.
    pub fn relative_luminance(self) -> f32 {
        fn chan(v: u8) -> f32 {
            let s = v as f32 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * chan(self.r) + 0.7152 * chan(self.g) + 0.0722 * chan(self.b)
    }

    /// WCAG contrast ratio between two opaque colors.
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

/// Complete semantic palette matching the approved Penpot artboards and `Design.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg_shell: Rgba,
    pub bg_canvas: Rgba,
    pub bg_elevated: Rgba,
    pub bg_dock: Rgba,
    pub bg_hover: Rgba,
    pub bg_active: Rgba,
    pub bg_resume: Rgba,

    pub line_subtle: Rgba,
    pub line_strong: Rgba,

    pub text_1: Rgba,
    pub text_2: Rgba,
    pub text_3: Rgba,

    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_soft: Rgba,
    pub accent_ink: Rgba,

    pub wave_idle: Rgba,
    pub shadow_panel: Rgba,
    pub shadow_dock: Rgba,
    pub shadow_btn: Rgba,
    pub scrim: Rgba,
    pub status_ok: Rgba,
}

/// Geometry & radius constants matching `themes/opencode/src/lib.rs` and `Design.md`.
pub mod radius {
    pub const XS: f32 = 2.0;
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 6.0;
    pub const LG: f32 = 8.0;
    pub const XL: f32 = 10.0;
    pub const CANVAS: f32 = 11.0;
    pub const DOCK: f32 = 13.0;
}

impl BuiltinTheme {
    pub const fn palette(self) -> Palette {
        match self {
            Self::SoundCloudDark => Palette {
                bg_shell: Rgba::rgb(0x08, 0x08, 0x08),
                bg_canvas: Rgba::rgb(0x12, 0x12, 0x12),
                bg_elevated: Rgba::rgb(0x1B, 0x1B, 0x1B),
                bg_dock: Rgba::new(0x18, 0x18, 0x18, 240),
                bg_hover: Rgba::new(0xFF, 0xFF, 0xFF, 14),
                bg_active: Rgba::new(0xFF, 0xFF, 0xFF, 23),
                bg_resume: Rgba::rgb(0x1F, 0x14, 0x10),

                line_subtle: Rgba::new(0xFF, 0xFF, 0xFF, 20),
                line_strong: Rgba::new(0xFF, 0xFF, 0xFF, 34),

                text_1: Rgba::rgb(0xF7, 0xF7, 0xF7),
                text_2: Rgba::rgb(0xA8, 0xA8, 0xA8),
                text_3: Rgba::rgb(0x6E, 0x6E, 0x6E),

                accent: Rgba::rgb(0xFD, 0x51, 0x00),
                accent_hover: Rgba::rgb(0xFF, 0x69, 0x1F),
                accent_soft: Rgba::new(0xFD, 0x51, 0x00, 34),
                accent_ink: Rgba::rgb(0x12, 0x0C, 0x09),

                wave_idle: Rgba::new(0xFF, 0xFF, 0xFF, 44),
                shadow_panel: Rgba::new(0, 0, 0, 128),
                shadow_dock: Rgba::new(0, 0, 0, 142),
                shadow_btn: Rgba::new(0, 0, 0, 96),
                scrim: Rgba::new(0, 0, 0, 150),
                status_ok: Rgba::rgb(0x30, 0xD1, 0x58),
            },
            Self::SoundCloudLight => Palette {
                bg_shell: Rgba::rgb(0xF2, 0xF2, 0xF1),
                bg_canvas: Rgba::rgb(0xFF, 0xFF, 0xFF),
                bg_elevated: Rgba::rgb(0xF6, 0xF6, 0xF5),
                bg_dock: Rgba::new(0xFF, 0xFF, 0xFF, 242),
                bg_hover: Rgba::new(0x00, 0x00, 0x00, 10),
                bg_active: Rgba::new(0x00, 0x00, 0x00, 18),
                bg_resume: Rgba::rgb(0xFF, 0xF0, 0xE6),

                line_subtle: Rgba::new(0x00, 0x00, 0x00, 18),
                line_strong: Rgba::new(0x00, 0x00, 0x00, 32),

                text_1: Rgba::rgb(0x14, 0x14, 0x14),
                text_2: Rgba::rgb(0x5C, 0x5C, 0x5C),
                text_3: Rgba::rgb(0x8C, 0x8C, 0x8C),

                accent: Rgba::rgb(0xEB, 0x4E, 0x00),
                accent_hover: Rgba::rgb(0xFF, 0x55, 0x00),
                accent_soft: Rgba::new(0xEB, 0x4E, 0x00, 26),
                accent_ink: Rgba::rgb(0xFF, 0xFF, 0xFF),

                wave_idle: Rgba::new(0x14, 0x14, 0x14, 38),
                shadow_panel: Rgba::new(0, 0, 0, 16),
                shadow_dock: Rgba::new(0, 0, 0, 32),
                shadow_btn: Rgba::new(0, 0, 0, 20),
                scrim: Rgba::new(0x14, 0x12, 0x12, 72),
                status_ok: Rgba::rgb(0x24, 0x8A, 0x3D),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_theme_uses_approved_soundcloud_orange_accent() {
        let p = BuiltinTheme::SoundCloudDark.palette();
        assert_eq!(p.accent, Rgba::rgb(0xFD, 0x51, 0x00));
    }

    #[test]
    fn primary_text_meets_wcag_aa_contrast_in_both_themes() {
        for theme in [BuiltinTheme::SoundCloudDark, BuiltinTheme::SoundCloudLight] {
            let p = theme.palette();
            assert!(
                p.text_1.contrast_ratio(p.bg_canvas) >= 12.0,
                "{theme:?} primary contrast too low"
            );
            assert!(
                p.text_2.contrast_ratio(p.bg_canvas) >= 4.5,
                "{theme:?} secondary contrast below AA"
            );
        }
    }

    #[test]
    fn rgba_packs_as_rrggbbaa() {
        assert_eq!(Rgba::rgb(0xFF, 0x55, 0x00).to_u32(), 0xFF55_00FF);
    }
}

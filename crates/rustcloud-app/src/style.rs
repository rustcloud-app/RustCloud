//! Bundled OFL fonts, color helpers, and the measured RustCloud type scale.
//!
//! Font pairing follows `rustcloud-design-craft/SKILL.md`:
//! - UI & track titles: `Inter` (variable, full Cyrillic)
//! - Data, timers, ranks, shortcuts: `OpenMono` v1.002 (SIL OFL, full Cyrillic, `tabular-nums`, `cv01`).

use rune::{Color, TextStyle};
use rustcloud_theme::Rgba;

static INTER_VARIABLE: &[u8] = include_bytes!("../assets/fonts/InterVariable.ttf");
static OPEN_MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/OpenMono-Regular.ttf");
static OPEN_MONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/OpenMono-Medium.ttf");

/// Font files passed to `AppSpec::fonts`.
pub const FONTS: &[&[u8]] = &[INTER_VARIABLE, OPEN_MONO_REGULAR, OPEN_MONO_MEDIUM];

/// `(sans, mono)` font family names passed to `AppSpec::families`.
pub const FAMILIES: (&str, &str) = ("Inter", "OpenMono");

#[inline]
pub fn rgba(c: Rgba) -> Color {
    Color::srgba_u8(c.r, c.g, c.b, c.a)
}

#[inline]
pub fn hex(value: u32) -> Color {
    rgba(Rgba::from_hex(value))
}

#[inline]
pub fn hex_alpha(value: u32, a: u8) -> Color {
    rgba(Rgba::from_hex(value).with_alpha(a))
}

/// Measured RustCloud typography roles.
pub mod ty {
    use super::TextStyle;

    pub const ONBOARDING_TITLE: TextStyle = TextStyle::new(34.0, 680.0).lh(38.0).tracking(-1.0);
    pub const STAGE_TITLE: TextStyle = TextStyle::new(28.0, 660.0).lh(32.0).tracking(-0.84);
    pub const KARAOKE_ACTIVE: TextStyle = TextStyle::new(40.0, 700.0).lh(48.0).tracking(-1.0);
    pub const KARAOKE_IDLE: TextStyle = TextStyle::new(26.0, 520.0).lh(34.0).tracking(-0.4);
    pub const LYRIC_ACTIVE: TextStyle = TextStyle::new(18.0, 680.0).lh(23.0).tracking(-0.28);
    pub const HERO_TITLE: TextStyle = TextStyle::new(19.0, 640.0).lh(23.0).tracking(-0.48);
    pub const SECTION_TITLE: TextStyle = TextStyle::new(17.0, 620.0).lh(21.0).tracking(-0.34);
    pub const BODY: TextStyle = TextStyle::new(14.0, 420.0).lh(21.0);
    pub const BODY_MEDIUM: TextStyle = TextStyle::new(14.0, 540.0).lh(21.0);
    pub const UI: TextStyle = TextStyle::new(13.0, 440.0).lh(20.0).tracking(-0.04);
    pub const UI_MEDIUM: TextStyle = TextStyle::new(13.0, 540.0).lh(20.0).tracking(-0.04);
    pub const UI_SEMIBOLD: TextStyle = TextStyle::new(13.0, 620.0).lh(18.0).tracking(-0.08);
    pub const UI_COMPACT: TextStyle = TextStyle::new(13.0, 460.0).lh(16.0).tracking(-0.04);
    pub const CAPTION: TextStyle = TextStyle::new(12.0, 450.0).lh(16.0);
    pub const CAPTION_MEDIUM: TextStyle = TextStyle::new(12.0, 540.0).lh(16.0);
    pub const MICRO: TextStyle = TextStyle::new(11.0, 500.0).lh(12.0).tracking(0.05);

    pub const MONO_DATA: TextStyle = TextStyle::new(11.5, 450.0)
        .lh(16.0)
        .mono()
        .features("'tnum' 1, 'cv01' 1");

    pub const MONO_MICRO: TextStyle = TextStyle::new(10.5, 500.0)
        .lh(12.0)
        .mono()
        .features("'tnum' 1, 'cv01' 1");
}

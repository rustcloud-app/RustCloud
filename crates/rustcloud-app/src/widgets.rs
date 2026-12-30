//! Reusable RustCloud UI primitives built directly on Rune elements.

use rune::tok::motion;
use rune::{Color, Drag, El, Icon, Image, Phase, SurfaceFit, Tx, col, el, icon, row, text};
use rustcloud_core::{MixCard, WaveformStyle, format_duration, sample_waveform};
use rustcloud_theme::{Palette, radius};

use crate::backend::{UiComment, UiTrack};

use crate::icons;
use crate::state::State;
use crate::style::{hex, hex_alpha, rgba, ty};

pub struct IconBtn {
    pub key: String,
    pub label: &'static str,
    pub glyph: &'static Icon,
    pub size: f32,
    pub box_size: f32,
    pub fg: Color,
    pub hover_bg: Color,
}

pub fn icon_btn(spec: IconBtn, on_press: impl Fn(&mut State) + 'static) -> El {
    el().key(spec.key)
        .role("button")
        .label(spec.label)
        .focusable(true)
        .size(spec.box_size, spec.box_size)
        .min_w(spec.box_size)
        .min_h(spec.box_size)
        .radius(radius::MD)
        .center()
        .hover(spec.hover_bg)
        .on_press(on_press)
        .child(icon(spec.glyph, spec.size).color(spec.fg).a11y_hidden())
}

pub fn icon_btn_tx(spec: IconBtn, on_press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    el().key(spec.key)
        .role("button")
        .label(spec.label)
        .focusable(true)
        .size(spec.box_size, spec.box_size)
        .radius(radius::MD)
        .center()
        .hover(spec.hover_bg)
        .motion(motion::SNAPPY)
        .on_press(on_press)
        .child(icon(spec.glyph, spec.size).color(spec.fg).a11y_hidden())
}

pub fn circle_play_btn(
    p: Palette,
    key: impl Into<String>,
    playing: bool,
    primary: bool,
    size: f32,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let icon_size = (size * 0.44).round();
    let mut b = el()
        .key(key.into())
        .role("button")
        .label(if playing {
            "Пауза"
        } else {
            "Играть"
        })
        .focusable(true)
        .size(size, size)
        .radius(size * 0.5)
        // Dark translucent pill keeps the white play glyph readable over bright/white covers.
        .fill(if primary {
            rgba(p.accent)
        } else {
            hex_alpha(0x0E0E10, 212)
        })
        .hover(if primary {
            rgba(p.accent_hover)
        } else {
            hex_alpha(0x1C1C20, 232)
        })
        .center()
        .motion(motion::SNAPPY)
        .on_press(on_press);
    if primary {
        b = b.shadow(3.0, 12.0, rgba(p.shadow_btn));
    } else {
        b = b
            .border(0.75, hex_alpha(0xFFFFFF, 58))
            .shadow(2.0, 8.0, hex_alpha(0x000000, 130));
    }
    let glyph = if playing { &icons::PAUSE } else { &icons::PLAY };
    let ic = icon(glyph, icon_size)
        .color(if primary {
            rgba(p.accent_ink)
        } else {
            hex(0xF5F5F5)
        })
        .a11y_hidden();
    b.child(ic)
}

pub fn pill_btn(
    p: Palette,
    key: impl Into<String>,
    label: &str,
    primary: bool,
    h: f32,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let fill = if primary { p.accent } else { p.bg_elevated };
    let hover = if primary { p.accent_hover } else { p.bg_hover };
    let fg = if primary { p.accent_ink } else { p.text_1 };
    let mut b = el()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .h(h)
        .px(16.0)
        .radius(radius::LG)
        .center()
        .fill(rgba(fill))
        .hover(rgba(hover))
        .motion(motion::SNAPPY)
        .on_press(on_press);
    if !primary {
        b = b.border(0.5, rgba(p.line_strong));
    } else {
        b = b.shadow(3.0, 12.0, rgba(p.shadow_btn));
    }
    b.child(
        text(label)
            .font(ty::UI_MEDIUM)
            .color(rgba(fg))
            .a11y_hidden(),
    )
}

pub fn tactile_switch(
    p: Palette,
    key: &str,
    label: &'static str,
    on: bool,
    flip: fn(&mut State),
) -> El {
    let (w, h, k) = (36.0, 20.0, 16.0);
    let inset = (h - k) / 2.0;
    let x = if on { w - k - inset } else { inset };
    let knob_fill = Color::WHITE;
    el().key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(w, h)
        .radius(h / 2.0)
        .fill(rgba(if on { p.accent } else { p.bg_active }))
        .border(0.5, rgba(if on { p.accent } else { p.line_strong }))
        .motion(motion::SNAPPY)
        .on_press(flip)
        .child(
            el().key(format!("{key}-knob"))
                .size(k, k)
                .absolute(x, inset)
                .radius(k / 2.0)
                .fill(knob_fill)
                .shadow(1.0, 3.0, rgba(p.shadow_btn))
                .a11y_hidden(),
        )
}

pub fn segmented(
    p: Palette,
    key: &str,
    labels: &[&str],
    selected: usize,
    seg_w: f32,
    on_select: impl Fn(&mut State, usize) + 'static,
) -> El {
    let on_select = std::rc::Rc::new(on_select);
    let pad = 2.0;
    let h = 28.0;
    let total_w = seg_w * labels.len() as f32 + pad * 2.0;
    let mut items = row().key(format!("{key}-items"));
    for (i, &label) in labels.iter().enumerate() {
        let active = i == selected;
        let cb = std::rc::Rc::clone(&on_select);
        items = items.child(
            el().key(format!("{key}-seg-{i}"))
                .role("segment")
                .label(label)
                .checked(active)
                .focusable(true)
                .size(seg_w, h - pad * 2.0)
                .radius(radius::SM)
                .center()
                .hover(if active {
                    Color::TRANSPARENT
                } else {
                    rgba(p.bg_hover)
                })
                .on_press(move |s: &mut State| cb(s, i))
                .child(
                    text(label)
                        .font(ty::CAPTION_MEDIUM)
                        .color(rgba(if active { p.text_1 } else { p.text_2 }))
                        .a11y_hidden(),
                ),
        );
    }
    el().key(key)
        .role("segmented")
        .size(total_w, h)
        .padding(pad)
        .radius(radius::MD)
        .fill(rgba(p.bg_shell))
        .border(0.5, rgba(p.line_subtle))
        .motion(motion::SNAPPY)
        .child(
            el().key(format!("{key}-ind"))
                .size(seg_w, h - pad * 2.0)
                .absolute(pad + selected as f32 * seg_w, pad)
                .radius(radius::SM)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_strong))
                .lead(motion::LEAD, motion::DEFAULT)
                .a11y_hidden(),
        )
        .child(items)
}

/// Square artwork card: real decoded cover art when ready, calm geometric disc placeholder offline.
pub fn track_art(color_hex: u32, size: f32, r: f32, cover: Option<&Image>) -> El {
    let dark_base = hex(color_hex);
    if let Some(img) = cover {
        return el()
            .size(size, size)
            .radius(r)
            .fill(dark_base)
            .border(0.5, Color::WHITE.alpha(0.14))
            .clip_rounded(r)
            .pixels_fit(img.pixels(), SurfaceFit::Fill);
    }
    let glyph_size = (size * 0.88).round();
    el().size(size, size)
        .radius(r)
        .fill(dark_base)
        .border(0.5, Color::WHITE.alpha(0.14))
        .center()
        .child(
            icon(&icons::ART_COVER_DISC, glyph_size)
                .color(Color::WHITE.alpha(0.45))
                .a11y_hidden(),
        )
}

/// Square `1:1` mix card showing the 1st track's real cover when loaded (placeholder disc offline).
pub fn mix_cover(
    p: Palette,
    mix: &MixCard,
    size: f32,
    active: bool,
    playing: bool,
    key_idx: usize,
    first_cover: Option<&Image>,
) -> El {
    let bg_art = if let Some(img) = first_cover {
        el().size(size, size)
            .radius(radius::XL)
            .clip_rounded(radius::XL)
            .pixels_fit(img.pixels(), SurfaceFit::Fill)
    } else {
        el().size(size, size).center().child(
            icon(&icons::ART_COVER_DISC, (size * 0.44).round())
                .color(hex_alpha(mix.accent_hex, 125))
                .a11y_hidden(),
        )
    };
    el().size(size, size)
        .radius(radius::XL)
        .fill(hex(mix.bg_hex))
        .border(
            if active { 1.0 } else { 0.5 },
            if active {
                rgba(p.accent)
            } else {
                hex_alpha(mix.accent_hex, 64)
            },
        )
        .clip_rounded(radius::XL)
        .child(bg_art)
        .child(
            el().absolute(10.0, 10.0)
                .px(8.0)
                .py(3.5)
                .radius(radius::SM)
                .fill(Color::BLACK.alpha(0.62))
                .border(0.5, hex_alpha(mix.accent_hex, 96))
                .child(
                    text(mix.tag)
                        .font(ty::MICRO)
                        .color(Color::WHITE.alpha(0.95)),
                ),
        )
        .child(
            el().absolute(size - 44.0, size - 44.0)
                .child(circle_play_btn(
                    p,
                    format!("mix-play-{key_idx}"),
                    active && playing,
                    active,
                    34.0,
                    move |s| {
                        let len = s.tracks.len().max(1);
                        let target = key_idx % len;
                        if s.active_track == target {
                            s.toggle_playing();
                        } else {
                            s.play_track(target, false);
                        }
                    },
                )),
        )
}

/// Compact uniform mini waveform rendered next to each row in Trending now.
pub fn mini_waveform(p: Palette, seed: u32, played_ratio: f32, active: bool) -> El {
    let count = 26usize;
    let bars = sample_waveform(count, seed);
    let mut r = row().gap(2.0).center_y().h(22.0);
    for (i, amp) in bars.into_iter().enumerate() {
        let frac = i as f32 / count as f32;
        let fill = if active && frac <= played_ratio {
            p.accent
        } else {
            p.wave_idle
        };
        let bh = (amp * 20.0).round().max(4.0);
        r = r.child(el().w(2.0).h(bh).radius(1.0).fill(rgba(fill)));
    }
    r.a11y_hidden()
}

pub struct WaveSpec<'a> {
    pub key: &'a str,
    pub bars_count: usize,
    pub bar_w: f32,
    pub fixed_gap: Option<f32>,
    pub seed: u32,
    pub custom_bars: Option<&'a [f32]>,
    pub height: f32,
    pub progress: f32,
    pub style: WaveformStyle,
    pub comments: &'a [UiComment],
    pub duration_sec: u32,
    pub interactive: bool,
}

/// Interactive timeline waveform scrubber with bars spanning 100% of width (1:1 pixel scrubbing).
/// Shared bar-slot index used by both waveform dots and live-comment stems so they never drift.
pub fn comment_bar_idx(timestamp_sec: u32, duration_sec: u32, bars_count: usize) -> usize {
    if duration_sec == 0 || bars_count <= 1 {
        return 0;
    }
    let pct = (timestamp_sec as f32 / duration_sec as f32).clamp(0.0, 0.99);
    (pct * (bars_count - 1) as f32).round() as usize
}

pub fn waveform_scrubber(p: Palette, w: WaveSpec<'_>) -> El {
    let amps: Vec<f32> = match w.custom_bars {
        Some(slice) if slice.len() == w.bars_count => slice.to_vec(),
        Some(slice) if !slice.is_empty() => (0..w.bars_count)
            .map(|i| slice[i * slice.len() / w.bars_count])
            .collect(),
        _ => sample_waveform(w.bars_count, w.seed),
    };
    let show_comments = !w.comments.is_empty() && w.duration_sec > 0 && w.bars_count > 1;
    let mut bar_markers: std::collections::HashMap<usize, (u32, f32)> =
        std::collections::HashMap::new();
    if show_comments {
        for c in w.comments.iter().take(24) {
            if c.timestamp_sec >= w.duration_sec {
                continue;
            }
            let pct = (c.timestamp_sec as f32 / w.duration_sec as f32).clamp(0.0, 0.99);
            let idx = comment_bar_idx(c.timestamp_sec, w.duration_sec, w.bars_count);
            bar_markers.entry(idx).or_insert((c.color_hex, pct));
        }
    }
    let total_h = w.height + if show_comments { 14.0 } else { 0.0 };

    // Fixed bar width + fixed pixel gap when `fixed_gap` is set (count changes, spacing never stretches!).
    let fixed_total_w = w
        .fixed_gap
        .map(|gap| (w.bars_count as f32 * (w.bar_w + gap) - gap).max(1.0));
    let mut track = row()
        .key(format!("{}-bars", w.key))
        .h(total_h)
        .center_y()
        .clip_rounded(0.0);
    if let (Some(gap), Some(fw)) = (w.fixed_gap, fixed_total_w) {
        track = track.w(fw).gap(gap);
    } else {
        track = track.w_full();
    }

    // Always sanitize progress so NaN/Inf/out-of-range values never hide the playhead or fill all bars.
    let clamped_prog = if w.progress.is_finite() {
        w.progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let head_px = fixed_total_w.map(|fw| {
        let usable = (fw - 6.0).max(0.0);
        2.0 + (clamped_prog * usable).clamp(0.0, usable)
    });
    let cutoff = (clamped_prog * w.bars_count as f32).round() as usize;
    let r = w.bar_w * 0.5;

    for (i, amp) in amps.into_iter().enumerate() {
        let played = match (head_px, w.fixed_gap) {
            (Some(px), Some(gap)) => {
                // Compare bar center straight against the exact playhead pixel so bars turn orange immediately.
                let bar_center = i as f32 * (w.bar_w + gap) + w.bar_w * 0.5;
                bar_center <= px + 1.0
            }
            _ => i < cutoff,
        };
        let shaped = match w.style {
            WaveformStyle::Pulse => amp,
            WaveformStyle::Fft => (amp * 1.15 - 0.08).clamp(0.16, 1.0),
            WaveformStyle::Line => 0.10 + (amp * 0.14),
        };
        let bar_h = match w.style {
            WaveformStyle::Line => (shaped * w.height * 0.65).round().max(2.0),
            WaveformStyle::Fft => (shaped * (w.height - 4.0)).round().max(3.0),
            WaveformStyle::Pulse => (shaped * (w.height - 4.0)).round().max(4.0),
        };
        let bar_color = if played { p.accent } else { p.wave_idle };
        if show_comments {
            let marker = if let Some(&(c_hex, _)) = bar_markers.get(&i) {
                el().w(w.bar_w)
                    .h(4.0)
                    .radius(2.0)
                    .fill(if played {
                        rgba(p.accent)
                    } else {
                        hex_alpha(c_hex, 215)
                    })
                    .a11y_hidden()
            } else {
                el().w(w.bar_w).h(4.0).a11y_hidden()
            };
            track = track.child(
                col()
                    .key(format!("{}-b-{i}", w.key))
                    .grow(1.0)
                    .min_w(0.0)
                    .h(total_h)
                    .gap(5.0)
                    .a11y_hidden()
                    .child(
                        el().w_full()
                            .h(w.height)
                            .center()
                            .child(el().w(w.bar_w).h(bar_h).radius(r).fill(rgba(bar_color))),
                    )
                    .child(el().w_full().h(6.0).center().child(marker)),
            );
        } else if w.fixed_gap.is_some() {
            track = track.child(
                el().key(format!("{}-b-{i}", w.key))
                    .w(w.bar_w)
                    .h(bar_h)
                    .radius(r)
                    .fill(rgba(bar_color))
                    .a11y_hidden(),
            );
        } else {
            track = track.child(
                el().key(format!("{}-b-{i}", w.key))
                    .grow(1.0)
                    .min_w(0.0)
                    .h(w.height)
                    .center()
                    .a11y_hidden()
                    .child(el().w(w.bar_w).h(bar_h).radius(r).fill(rgba(bar_color))),
            );
        }
    }

    // Exact playhead line clamped strictly inside `[2, fw - 4]` so neither the playhead nor the
    // outer bars can bleed past the container edges at 0% or 100%.
    let playhead = if let Some(fw) = fixed_total_w {
        let usable = (fw - 6.0).max(0.0);
        let px = 2.0 + (clamped_prog * usable).clamp(0.0, usable);
        el().key(format!("{}-head", w.key))
            .absolute(px, 0.0)
            .w(2.0)
            .h(w.height)
            .radius(1.0)
            .fill(Color::WHITE.alpha(0.92 * (p.text_1.a as f32 / 255.0)))
            .a11y_hidden()
    } else {
        row()
            .key(format!("{}-head", w.key))
            .absolute(0.0, 0.0)
            .w_full()
            .h(w.height)
            .px(2.0)
            .center_y()
            .a11y_hidden()
            .child(el().grow(clamped_prog.clamp(0.0001, 1.0)).a11y_hidden())
            .child(
                el().w(2.0)
                    .h(w.height)
                    .radius(1.0)
                    .fill(Color::WHITE.alpha(0.92 * (p.text_1.a as f32 / 255.0)))
                    .a11y_hidden(),
            )
            .child(
                el().grow((1.0 - clamped_prog).clamp(0.0001, 1.0))
                    .a11y_hidden(),
            )
    };

    // Full-area continuous drag/scrub layer (no magnetic snap, 1:1 with the visible bars).
    // Locks `s.scrubbing` throughout the gesture so incoming AudioState ticks never snap the bar back.
    let inner_w_el = match fixed_total_w {
        Some(fw) => el().w(fw).h(total_h).clip_rounded(0.0).clip_y(),
        None => el().w_full().h(total_h).clip_rounded(0.0).clip_y(),
    };
    let mut inner = inner_w_el.child(track).child(playhead);
    if w.interactive {
        let is_feed = w.key == "feed-wave";
        let scrub_hit = el()
            .key(format!("{}-scrub", w.key))
            .absolute(0.0, 0.0)
            .w_full()
            .h(w.height)
            .on_drag(move |s: &mut State, d: &mut Drag, _tx: &mut Tx| {
                let dur = s.feed_preview_dur_sec.max(1.0);
                let snip_lo = s.feed_preview_start_ratio * dur;
                let snip_len =
                    ((s.feed_preview_end_ratio - s.feed_preview_start_ratio) * dur).max(1.0);
                if d.phase == Phase::Up && d.cancelled() {
                    if is_feed {
                        s.feed_preview_pos_sec = snip_lo + d.data * snip_len;
                    } else {
                        s.progress = d.data;
                    }
                    s.scrubbing = false;
                    return;
                }
                if d.phase == Phase::Down {
                    d.data = if is_feed {
                        ((s.feed_preview_pos_sec - snip_lo) / snip_len).clamp(0.0, 1.0)
                    } else {
                        s.progress
                    };
                    s.scrubbing = true;
                }
                let ratio = (d.x / d.w.max(1.0)).clamp(0.0, 1.0);
                if is_feed {
                    s.feed_preview_pos_sec = snip_lo + ratio * snip_len;
                } else {
                    s.progress = ratio;
                }
                if d.phase == Phase::Up {
                    s.scrubbing = false;
                    if is_feed {
                        s.seek_feed_preview(ratio);
                    } else {
                        s.seek_to(ratio);
                    }
                } else {
                    s.scrubbing = true;
                }
            });
        inner = inner.child(scrub_hit);
    }

    el().key(w.key)
        .role(if w.interactive { "slider" } else { "img" })
        .label("Шкала воспроизведения")
        .w_full()
        .h(total_h)
        .clip_rounded(0.0)
        .clip_y()
        // Anchor inner wave absolutely so fixed-gap bars never inflate flex row min-width
        // and push right-side dock controls outside the player bar.
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h(total_h)
                .px(2.0)
                .center()
                .clip_rounded(0.0)
                .child(inner),
        )
}

pub struct QuickPickSpec<'a> {
    pub idx: usize,
    pub track: &'a UiTrack,
    pub active: bool,
    pub playing: bool,
    pub marquee_offset: f32,
    pub cover: Option<&'a Image>,
}

/// Compact 2-column quick-pick tile on Home with strict equal width and marquee title scroll.
pub fn quick_pick_tile(p: Palette, q: QuickPickSpec<'_>) -> El {
    let idx = q.idx;
    let track = q.track;
    let active = q.active;
    let playing = q.playing;
    let marquee_offset = q.marquee_offset;
    let cover = q.cover;
    let tr_for_tile = track.clone();
    let tr_for_play = track.clone();
    el().key(format!("qp-{idx}"))
        .role("button")
        .label(format!("Воспроизвести {}", track.title))
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(56.0)
        .padding(5.0)
        .radius(radius::XL)
        .clip_rounded(radius::XL)
        .fill(rgba(if active { p.bg_active } else { p.bg_elevated }))
        .border(
            if active { 1.0 } else { 0.5 },
            rgba(if active { p.accent } else { p.line_subtle }),
        )
        .hover(rgba(p.bg_hover))
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut State| s.play_track_obj(tr_for_tile.clone(), false))
        .child(
            row()
                .w_full()
                .h_full()
                .center_y()
                .gap(11.0)
                .pr(5.0)
                .child(track_art(track.art_hex, 46.0, radius::MD, cover))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            el().w_full()
                                .h(19.0)
                                .clip_rounded(0.0)
                                .clip_fade(0.0, 0.0, 14.0, 0.0)
                                .child(
                                    text(track.title.clone())
                                        .font(ty::UI_MEDIUM)
                                        .color(rgba(if active { p.accent } else { p.text_1 }))
                                        .single_line()
                                        .absolute(if active { -marquee_offset } else { 0.0 }, 0.0),
                                ),
                        )
                        .child(
                            el().w_full().h(16.0).clip_rounded(0.0).child(
                                text(track.artist.clone())
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .single_line()
                                    .truncate_fade(),
                            ),
                        ),
                )
                .child(
                    text(format_duration(track.duration_sec))
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_3)),
                )
                .child(circle_play_btn(
                    p,
                    format!("qp-play-{idx}"),
                    active && playing,
                    active,
                    30.0,
                    move |s| {
                        if s.current_track().id == tr_for_play.id {
                            s.toggle_playing();
                        } else {
                            s.play_track_obj(tr_for_play.clone(), false);
                        }
                    },
                )),
        )
}

pub struct TrackRowSpec<'a> {
    pub key_prefix: &'a str,
    pub idx: usize,
    pub track: &'a UiTrack,
    pub active: bool,
    pub playing: bool,
    pub liked: bool,
    pub row_h: f32,
    pub progress: f32,
    pub cover: Option<&'a Image>,
}

/// Trending / catalog track row with tabular rank, circular Play button, mini waveform, heart, and duration.
pub fn track_row(p: Palette, r: TrackRowSpec<'_>) -> El {
    let idx = r.idx;
    let track = r.track;
    let track_id = track.id;
    let tr_for_row = track.clone();
    let tr_for_play = track.clone();
    row()
        .key(format!("{}-{idx}", r.key_prefix))
        .h(r.row_h)
        .w_full()
        .px(12.0)
        .gap(11.0)
        .center_y()
        .radius(radius::LG)
        .fill(rgba(if r.active {
            p.accent_soft
        } else {
            p.bg_canvas.with_alpha(0)
        }))
        .border(
            0.5,
            rgba(if r.active {
                p.accent.with_alpha(72)
            } else {
                p.line_subtle.with_alpha(0)
            }),
        )
        .hover(rgba(p.bg_hover))
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut State| s.play_track_obj(tr_for_row.clone(), true))
        .child(
            text(if r.key_prefix == "lib" {
                format!("{:02}", idx + 1)
            } else {
                track.rank.clone()
            })
            .font(ty::MONO_DATA)
            .color(rgba(if r.active { p.accent } else { p.text_3 }))
            .w(22.0),
        )
        .child(circle_play_btn(
            p,
            format!("{}-play-{idx}", r.key_prefix),
            r.active && r.playing,
            r.active,
            28.0,
            move |s| {
                if s.current_track().id == track_id {
                    s.toggle_playing();
                } else {
                    s.play_track_obj(tr_for_play.clone(), false);
                }
            },
        ))
        .child(track_art(track.art_hex, 34.0, radius::MD, r.cover))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(track.title.clone())
                        .font(ty::UI_MEDIUM)
                        .color(rgba(if r.active { p.accent } else { p.text_1 }))
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(track.artist.clone())
                        .font(ty::CAPTION)
                        .color(rgba(p.text_2))
                        .single_line()
                        .truncate_fade(),
                ),
        )
        .child(mini_waveform(
            p,
            track.id as u32,
            if r.active { r.progress } else { 0.0 },
            r.active,
        ))
        .child(
            text(track.plays.clone())
                .font(ty::MONO_DATA)
                .color(rgba(p.text_3))
                .w(46.0),
        )
        .child(icon_btn(
            IconBtn {
                key: format!("{}-like-{idx}", r.key_prefix),
                label: "Нравится",
                glyph: if r.liked {
                    &icons::HEART_FILL
                } else {
                    &icons::HEART_LINE
                },
                size: 14.0,
                box_size: 26.0,
                fg: rgba(if r.liked { p.accent } else { p.text_3 }),
                hover_bg: rgba(p.bg_hover),
            },
            move |s: &mut State| s.toggle_like_id(track_id),
        ))
        .child(
            text(if track.snipped {
                "30s".to_owned()
            } else {
                format_duration(track.duration_sec)
            })
            .font(ty::MONO_DATA)
            .color(rgba(if track.snipped { p.accent } else { p.text_2 }))
            .w(42.0),
        )
}

#[cfg(test)]
mod tests {
    use super::comment_bar_idx;

    #[test]
    fn comment_bar_idx_handles_bounds_and_matches_slot_grid() {
        assert_eq!(comment_bar_idx(0, 200, 156), 0);
        assert_eq!(comment_bar_idx(10, 0, 156), 0);
        assert_eq!(comment_bar_idx(10, 200, 1), 0);
        let mid = comment_bar_idx(100, 200, 156);
        assert!((mid as i32 - 78).abs() <= 1, "unexpected midpoint {mid}");
        assert!(comment_bar_idx(250, 200, 156) < 156);
    }
}

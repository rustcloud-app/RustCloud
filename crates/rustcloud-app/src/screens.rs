//! RustCloud desktop shell and all 6 approved screens.

use rune::tok::motion;
use rune::{
    Anim, Color, Curve, Cx, Drag, Easing, El, Icon, Phase, PointerButton, ScrollSpec, Transition,
    Tx, col, el, icon, row, secret_input, text, text_input,
};
use rustcloud_api::is_soundcloud_url;
use rustcloud_audio::EqPreset;
use rustcloud_core::{
    ArtistTab, DEMO_MIXES, DEMO_PLAYLISTS, Genre, HeroBgEffect, LyricLine, Route, StreamCodec,
    WaveMood, WaveformStyle, format_duration,
};
use rustcloud_theme::{BuiltinTheme, Palette, radius};

use crate::backend::{
    BackendCmd, LOCAL_PLAYLIST_ID_BASE, LiveStatus, LyricsStatus, UiPlaylist, UiResolved, UiTrack,
    format_compact,
};
use crate::icons;
use crate::state::{
    FeedTab, LikesTab, SettingsSection, State, compute_marquee_offset, format_bytes_ru,
    greeting_text, magnetic_eq_gain, magnetic_retention_idx, magnetic_storage_limit_gb,
    retention_label,
};
use crate::style::{hex, hex_alpha, rgba, ty};
use crate::widgets::{
    IconBtn, QuickPickSpec, TrackRowSpec, WaveSpec, circle_play_btn, comment_bar_idx, icon_btn,
    icon_btn_tx, mini_waveform, mix_cover, pill_btn, quick_pick_tile, segmented, tactile_switch,
    track_art, track_row, waveform_scrubber,
};

fn map_fft_bars(bands: &[f32], bars_count: usize) -> Vec<f32> {
    let n = bands.len();
    (0..bars_count)
        .map(|i| {
            let pos = (i as f32 / bars_count.saturating_sub(1).max(1) as f32) * (n - 1) as f32;
            let lo = pos.floor() as usize;
            let hi = (lo + 1).min(n - 1);
            let frac = pos - lo as f32;
            let v = bands[lo] * (1.0 - frac) + bands[hi] * frac;
            (0.14 + v * 0.86).clamp(0.14, 1.0)
        })
        .collect()
}

/// Returns waveform bars for the active track. In `FFT` mode, maps live spectrum bands
/// directly from bass (left) through mids to treble (right).
pub(crate) fn active_wave_bars(s: &State, seed: u32, bars_count: usize) -> Option<Vec<f32>> {
    let _ = seed;
    if s.waveform == WaveformStyle::Fft
        && !s.auto_eco
        && let Some(ref bands) = s.live_fft
    {
        return Some(map_fft_bars(bands, bars_count));
    }
    s.active_waveform.clone()
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let p = s.theme.palette();
    if s.route == Route::Onboarding {
        return onboarding_screen(s, p);
    }

    let sidebar_el = sidebar(s, p);
    let main_canvas = canvas(s, p);

    let mut body_row = row()
        .key("shell-row")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .px(8.0)
        .pb(8.0)
        .gap(8.0)
        .child(sidebar_el)
        .child(main_canvas);

    if s.queue_open {
        body_row = body_row.child(queue_drawer(s, p));
    }

    if s.palette_open {
        body_row = body_row.child(command_palette(s, p));
    }

    if s.auth_modal_open {
        body_row = body_row.child(auth_modal(s, p));
    }

    if s.create_pl_open {
        body_row = body_row.child(create_playlist_modal(s, p));
    }

    if s.add_pl_track.is_some() {
        body_row = body_row.child(add_to_playlist_modal(s, p));
    }

    if s.karaoke_open {
        body_row = body_row.child(karaoke_overlay(s, p));
    }

    // Single shared Player Dock hoisted above both `canvas` and `karaoke_overlay` so toggling
    // karaoke smoothly morphs its width/position instead of unmounting and recreating it.
    // Hidden in Feed so the isolated preview stage never competes with the main track dock.
    if s.route != Route::Feed || s.karaoke_open {
        body_row = body_row.child(player_dock(s, p));
    }

    if s.update_modal_open && s.update_info.is_some() {
        body_row = body_row.child(update_modal(s, p));
    }

    if !s.boot_done {
        body_row = body_row.child(boot_overlay(s, p));
    }

    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(rgba(p.bg_shell))
        .pointer_buttons([PointerButton::Back, PointerButton::Forward])
        .on_press(|s: &mut State, tx: &mut Tx| match tx.button() {
            PointerButton::Back => {
                s.go_back();
            }
            PointerButton::Forward => {
                s.go_forward();
            }
            _ => {}
        })
        .child(window_bar(p))
        .child(body_row)
}

/// Full-width recessed window titlebar above both sidebar & canvas (always draggable & visible).
fn window_bar(p: Palette) -> El {
    row()
        .key("window-bar")
        .w_full()
        .h(36.0)
        .pl(14.0)
        .pr(4.0)
        .justify_between()
        .center_y()
        .window_drag()
        .child(
            text(concat!("v", env!("CARGO_PKG_VERSION")))
                .font(ty::MONO_MICRO)
                .color(rgba(p.text_3))
                .a11y_hidden(),
        )
        .child(window_controls(p))
}

/// Shared Logo Reveal matching the approved Penpot prototype (`boot-reveal-ru-dark.png`):
/// Fixed 96px logo & fixed hairline rings scaled strictly via GPU `.scale()` + `Anim::INSTANT`
/// (zero SVG re-rasterization per frame) while thumbnails load smoothly in the background.
fn boot_overlay(s: &State, p: Palette) -> El {
    let t = s.boot_progress.clamp(0.0, 1.0);
    let smooth = |u: f32| {
        let c = u.clamp(0.0, 1.0);
        c * c * (3.0 - 2.0 * c)
    };
    // Track live overlay dimensions via `on_layout` so the logo stays centered on resize/maximize.
    let (cx, cy) = (s.boot_size.0 * 0.5, s.boot_size.1 * 0.5);
    let (tx, ty_pos) = (39.0_f32, 27.0_f32);

    // 1. Background #080808 stays solid during intro/hold, then dissolves evenly during glide.
    let glide_e = smooth(((t - 0.44) / 0.56).clamp(0.0, 1.0));
    let bg_a = ((1.0 - glide_e) * 255.0).round() as u8;

    // 2. Shared-element logo: scale 0.90 -> 1.00 on intro, then glide center -> sidebar corner (scale -> 38/96).
    let intro_e = smooth((t / 0.24).clamp(0.0, 1.0));
    let cur_x = cx + (tx - cx) * glide_e;
    let cur_y = cy + (ty_pos - cy) * glide_e;
    let logo_scale = if t < 0.44 {
        0.90 + 0.10 * intro_e
    } else {
        1.0 + (38.0 / 96.0 - 1.0) * glide_e
    };
    let logo_a = if t < 0.20 {
        (intro_e * 255.0).round() as u8
    } else {
        255
    };

    // 3. Two hairline 1px echo arcs around center during intro and gentle hold while covers load.
    let echo_fade_out = 1.0 - smooth(((t - 0.44) / 0.18).clamp(0.0, 1.0));
    let cycle_p = if t >= 0.44 && s.boot_release_secs.is_none() {
        // Holding for background thumbnails: loop a calm, breathing echo every 1.15s.
        ((s.boot_echo_secs - 0.42).max(0.0) / 1.15).fract()
    } else {
        ((t - 0.14) / 0.36).clamp(0.0, 1.0)
    };
    let ring1_p = cycle_p;
    let ring2_p = (cycle_p - 0.22).clamp(0.0, 1.0) / 0.78;
    let r1_a = ((1.0 - ring1_p) * ring1_p.min(0.25) * 4.0 * 0.34 * echo_fade_out * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let r2_a = ((1.0 - ring2_p) * ring2_p.min(0.25) * 4.0 * 0.24 * echo_fade_out * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;

    let mut overlay = el()
        .key("boot-overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(rgba(p.bg_shell.with_alpha(bg_a)))
        .on_layout(|s: &mut State, r: [f32; 4]| {
            if r[2] > 1.0
                && r[3] > 1.0
                && ((s.boot_size.0 - r[2]).abs() > 0.5 || (s.boot_size.1 - r[3]).abs() > 0.5)
            {
                s.boot_size = (r[2], r[3]);
            }
        })
        .a11y_hidden();

    if r1_a > 0 {
        overlay = overlay.child(
            el().key("boot-ring-1")
                .absolute(cx - 64.0, cy - 64.0)
                .size(128.0, 128.0)
                .radius(64.0)
                .border(1.0, rgba(p.accent.with_alpha(r1_a)))
                .scale(0.92 + 0.56 * smooth(ring1_p))
                .scale_motion(Anim::INSTANT)
                .a11y_hidden(),
        );
    }
    if r2_a > 0 {
        overlay = overlay.child(
            el().key("boot-ring-2")
                .absolute(cx - 84.0, cy - 84.0)
                .size(168.0, 168.0)
                .radius(84.0)
                .border(1.0, rgba(p.accent.with_alpha(r2_a)))
                .scale(0.90 + 0.72 * smooth(ring2_p))
                .scale_motion(Anim::INSTANT)
                .a11y_hidden(),
        );
    }

    overlay.child(
        el().key("boot-logo")
            .absolute(cur_x - 48.0, cur_y - 48.0)
            .size(96.0, 96.0)
            .scale(logo_scale)
            .scale_motion(Anim::INSTANT)
            .center()
            .a11y_hidden()
            .child(
                icon(&icons::LOGO, 96.0)
                    .color(rgba(p.accent.with_alpha(logo_a)))
                    .a11y_hidden(),
            ),
    )
}

fn onboarding_screen(s: &State, p: Palette) -> El {
    let step = s.onboarding_step.min(2);
    let theme_idx = usize::from(!s.theme.is_dark());
    let wave_idx = match s.waveform {
        WaveformStyle::Pulse => 0,
        WaveformStyle::Fft => 1,
        WaveformStyle::Line => 2,
    };

    let mut dots = row().gap(6.0).center_y();
    for d in 0..3u8 {
        dots = dots.child(
            el().w(if d == step { 18.0 } else { 8.0 })
                .h(5.0)
                .radius(2.5)
                .motion(motion::SNAPPY)
                .fill(rgba(if d == step { p.accent } else { p.bg_active }))
                .a11y_hidden(),
        );
    }

    let step_body = match step {
        0 => {
            let preview_tile = |key: &'static str,
                                label: &'static str,
                                is_dark: bool,
                                active: bool| {
                let bg = if is_dark {
                    hex(0x0D0D0D)
                } else {
                    hex(0xF2F2F1)
                };
                let bar = if is_dark { hex(0x181818) } else { Color::WHITE };
                let dock = if is_dark { hex(0x242424) } else { Color::WHITE };
                let bcol = if active {
                    rgba(p.accent)
                } else {
                    rgba(p.line_strong)
                };
                let bw = if active { 1.5 } else { 0.7 };
                col()
                    .key(key)
                    .role("button")
                    .label(label)
                    .checked(active)
                    .focusable(true)
                    .grow(1.0)
                    .gap(10.0)
                    .center()
                    .on_press(move |s: &mut State| {
                        s.set_theme(if is_dark {
                            BuiltinTheme::SoundCloudDark
                        } else {
                            BuiltinTheme::SoundCloudLight
                        });
                    })
                    .child(
                        row()
                            .w_full()
                            .h(140.0)
                            .padding(12.0)
                            .gap(10.0)
                            .radius(10.0)
                            .fill(bg)
                            .border(bw, bcol)
                            .child(el().w(44.0).h_full().radius(5.0).fill(bar))
                            .child(
                                col().grow(1.0).h_full().justify_end().child(
                                    row()
                                        .w_full()
                                        .h(24.0)
                                        .px(6.0)
                                        .center_y()
                                        .radius(5.0)
                                        .fill(dock)
                                        .child(
                                            el().size(11.0, 11.0).radius(5.5).fill(rgba(p.accent)),
                                        ),
                                ),
                            ),
                    )
                    .child(
                        text(label)
                            .font(if active { ty::UI_MEDIUM } else { ty::UI })
                            .color(rgba(if active { p.text_1 } else { p.text_2 })),
                    )
            };
            col()
                .w_full()
                .gap(20.0)
                .child(
                    col()
                        .gap(6.0)
                        .child(
                            text("Выберите тему")
                                .font(ty::HERO_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            text("Тёмная меньше утомляет ночью, светлая хорошо читается днём.")
                                .font(ty::BODY)
                                .color(rgba(p.text_2))
                                .w_full()
                                .wrap(),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(14.0)
                        .child(preview_tile(
                            "onb-theme-dark",
                            "Тёмная",
                            true,
                            theme_idx == 0,
                        ))
                        .child(preview_tile(
                            "onb-theme-light",
                            "Светлая",
                            false,
                            theme_idx == 1,
                        )),
                )
                .child(
                    el().key("onb-next-1")
                        .role("button")
                        .label("Далее")
                        .focusable(true)
                        .w_full()
                        .h(44.0)
                        .radius(10.0)
                        .fill(rgba(p.accent))
                        .hover(rgba(p.accent_hover))
                        .center()
                        .on_press(|s: &mut State| s.onboarding_step = 1)
                        .child(
                            text("Далее")
                                .font(ty::UI_SEMIBOLD)
                                .color(rgba(p.accent_ink))
                                .a11y_hidden(),
                        ),
                )
        }
        1 => col()
            .w_full()
            .gap(18.0)
            .child(
                col()
                    .gap(6.0)
                    .child(
                        text("Звук и волна")
                            .font(ty::HERO_TITLE)
                            .color(rgba(p.text_1)),
                    )
                    .child(
                        text("Живая шкала в плеере и режим экономии в фоне.")
                            .font(ty::BODY)
                            .color(rgba(p.text_2))
                            .w_full()
                            .wrap(),
                    ),
            )
            .child(
                el().w_full()
                    .h(94.0)
                    .px(18.0)
                    .center_y()
                    .radius(10.0)
                    .fill(rgba(p.bg_elevated))
                    .border(0.5, rgba(p.line_subtle))
                    .child({
                        let demo_fft: Option<Vec<f32>> =
                            (s.waveform == WaveformStyle::Fft).then(|| {
                                if let Some(ref live) = s.live_fft {
                                    let n = live.len();
                                    (0..52usize)
                                        .map(|i| {
                                            let pos = (i as f32 / 51.0) * (n - 1) as f32;
                                            let lo = pos.floor() as usize;
                                            let hi = (lo + 1).min(n - 1);
                                            let frac = pos - lo as f32;
                                            (live[lo] * (1.0 - frac) + live[hi] * frac)
                                                .clamp(0.14, 1.0)
                                        })
                                        .collect()
                                } else {
                                    // Smooth harmonic envelope (zero erratic flicker).
                                    let phase = if s.auto_eco {
                                        0.9
                                    } else {
                                        s.clock_secs as f32 * 1.45
                                    };
                                    (0..52usize)
                                        .map(|i| {
                                            let t = i as f32 / 51.0;
                                            let tilt = (1.0 - t * 0.52).powf(0.9);
                                            let a = 0.5 + 0.5 * (t * 6.5 - phase).sin();
                                            let b = 0.5 + 0.5 * (t * 13.0 + phase * 0.7).cos();
                                            ((0.20 + a * 0.44 + b * 0.24) * tilt).clamp(0.14, 0.96)
                                        })
                                        .collect()
                                }
                            });
                        waveform_scrubber(
                            p,
                            WaveSpec {
                                key: "onb-wave-preview",
                                bars_count: 52,
                                bar_w: 3.0,
                                fixed_gap: None,
                                seed: 101,
                                custom_bars: demo_fft.as_deref(),
                                height: 52.0,
                                progress: 0.56,
                                style: s.waveform,
                                comments: &[],
                                duration_sec: 180,
                                interactive: false,
                            },
                        )
                    }),
            )
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(segmented(
                        p,
                        "onb-wave",
                        &["Пульс", "FFT", "Линия"],
                        wave_idx,
                        82.0,
                        |s, i| s.set_waveform(WaveformStyle::ALL[i.min(2)]),
                    ))
                    .child(pill_btn(
                        p,
                        "onb-preview-play",
                        if s.playing && s.cmd_tx.is_some() {
                            "Пауза"
                        } else {
                            "Пример"
                        },
                        false,
                        30.0,
                        |s| s.toggle_onboarding_preview(),
                    )),
            )
            .child(
                row()
                    .w_full()
                    .px(14.0)
                    .py(12.0)
                    .justify_between()
                    .center_y()
                    .radius(10.0)
                    .fill(rgba(p.bg_elevated))
                    .border(0.5, rgba(p.line_subtle))
                    .child(
                        col()
                            .gap(2.0)
                            .child(
                                text("Eco-режим в трее")
                                    .font(ty::UI_MEDIUM)
                                    .color(rgba(p.text_1)),
                            )
                            .child(
                                text("Останавливать анимации в фоне")
                                    .font(ty::MICRO)
                                    .color(rgba(p.text_3)),
                            ),
                    )
                    .child(tactile_switch(
                        p,
                        "onb-eco",
                        "Eco-режим в трее",
                        s.eco_background,
                        |s| s.set_eco(!s.eco_background),
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .child(pill_btn(p, "onb-back-2", "Назад", false, 44.0, |s| {
                        s.onboarding_step = 0;
                    }))
                    .child(
                        el().key("onb-next-2")
                            .role("button")
                            .label("Далее")
                            .focusable(true)
                            .grow(1.0)
                            .h(44.0)
                            .radius(10.0)
                            .fill(rgba(p.accent))
                            .hover(rgba(p.accent_hover))
                            .center()
                            .on_press(|s: &mut State| s.onboarding_step = 2)
                            .child(
                                text("Далее")
                                    .font(ty::UI_SEMIBOLD)
                                    .color(rgba(p.accent_ink))
                                    .a11y_hidden(),
                            ),
                    ),
            ),
        _ => {
            let mut perks = col()
                .w_full()
                .padding(14.0)
                .gap(10.0)
                .radius(10.0)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle));
            for line in [
                "Лайки и подписки синхронизируются с SoundCloud",
                "Персональная Волна и свежие треки из Ленты",
                "Токен хранится только в OS Keyring Windows",
            ] {
                perks = perks.child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(el().size(6.0, 6.0).radius(3.0).fill(rgba(p.accent)))
                        .child(
                            text(line)
                                .font(ty::CAPTION)
                                .color(rgba(p.text_1))
                                .grow(1.0)
                                .wrap(),
                        ),
                );
            }
            col()
                .w_full()
                .gap(16.0)
                .child(
                    col()
                        .gap(6.0)
                        .child(
                            text("Подключите аккаунт")
                                .font(ty::HERO_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            text("Для лайков, подписок и личной ленты. Можно пропустить.")
                                .font(ty::BODY)
                                .color(rgba(p.text_2))
                                .w_full()
                                .wrap(),
                        ),
                )
                .child(perks)
                .child(
                    el().key("onb-connect")
                        .role("button")
                        .label("Войти через SoundCloud")
                        .focusable(true)
                        .w_full()
                        .h(44.0)
                        .radius(10.0)
                        .fill(rgba(p.accent))
                        .hover(rgba(p.accent_hover))
                        .center()
                        .on_press(|s: &mut State| {
                            s.complete_onboarding();
                            s.start_webview_signin_direct();
                        })
                        .child(
                            row()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    icon(&icons::GLOBE, 15.0)
                                        .color(rgba(p.accent_ink))
                                        .a11y_hidden(),
                                )
                                .child(
                                    text("Войти через SoundCloud")
                                        .font(ty::UI_SEMIBOLD)
                                        .color(rgba(p.accent_ink))
                                        .a11y_hidden(),
                                ),
                        ),
                )
                .child(
                    el().key("onb-guest")
                        .role("button")
                        .label("Продолжить как гость")
                        .focusable(true)
                        .w_full()
                        .h(38.0)
                        .radius(8.0)
                        .fill(rgba(p.bg_elevated))
                        .border(0.5, rgba(p.line_subtle))
                        .hover(rgba(p.bg_hover))
                        .center()
                        .on_press(|s: &mut State| s.complete_onboarding())
                        .child(
                            text("Продолжить как гость")
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(p.text_2))
                                .a11y_hidden(),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .center_y()
                        .child(pill_btn(p, "onb-back-3", "Назад", false, 36.0, |s| {
                            s.onboarding_step = 1;
                        }))
                        .child(
                            text("Тренды и Поиск доступны без входа")
                                .font(ty::MICRO)
                                .color(rgba(p.text_3))
                                .grow(1.0)
                                .wrap(),
                        ),
                )
        }
    };

    col()
        .key("onboarding")
        .w_full()
        .h_full()
        .fill(rgba(p.bg_shell))
        .child(window_bar(p))
        .child(
            row()
                .w_full()
                .h(44.0)
                .px(24.0)
                .justify_between()
                .center_y()
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(icon(&icons::LOGO, 28.0).color(rgba(p.accent)).a11y_hidden())
                        .child(
                            text("RustCloud")
                                .font(ty::UI_SEMIBOLD)
                                .color(rgba(p.text_1)),
                        ),
                )
                .child(
                    el().key("onb-skip")
                        .role("button")
                        .label("Пропустить приветствие")
                        .focusable(true)
                        .h(28.0)
                        .px(10.0)
                        .radius(radius::MD)
                        .hover(rgba(p.bg_hover))
                        .center_y()
                        .on_press(|s: &mut State| s.complete_onboarding())
                        .child(
                            row()
                                .gap(5.0)
                                .center_y()
                                .child(
                                    text("Пропустить")
                                        .font(ty::CAPTION_MEDIUM)
                                        .color(rgba(p.text_2)),
                                )
                                .child(
                                    icon(&icons::FORWARD, 13.0)
                                        .color(rgba(p.text_2))
                                        .a11y_hidden(),
                                ),
                        ),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .w_full()
                .px(20.0)
                .pb(20.0)
                .center()
                .gap(22.0)
                .child(
                    col()
                        .center()
                        .gap(8.0)
                        .child(
                            text("Первая настройка")
                                .font(ty::ONBOARDING_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            text("3 коротких шага. Всё можно изменить позже в Настройках.")
                                .font(ty::BODY)
                                .color(rgba(p.text_2)),
                        ),
                )
                .child(
                    col()
                        .key("onb-card")
                        .w(440.0)
                        .padding(24.0)
                        .gap(20.0)
                        .radius(16.0)
                        .fill(rgba(p.bg_canvas))
                        .border(0.7, rgba(p.line_strong))
                        .shadow(12.0, 32.0, rgba(p.shadow_panel))
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .center_y()
                                .child(dots)
                                .child(
                                    text(format!("{} / 3", step + 1))
                                        .font(ty::MONO_MICRO)
                                        .color(rgba(p.text_3)),
                                ),
                        )
                        .child(step_body),
                ),
        )
}

fn sidebar(s: &State, p: Palette) -> El {
    let w = if s.sidebar_collapsed { 58.0 } else { 224.0 };
    let mut bar = col()
        .key("sidebar")
        .w(w)
        .h_full()
        .px(6.0)
        .py(8.0)
        .gap(16.0)
        .motion(motion::SETTLE);

    // Brand row + collapse trigger.
    let brand_row = if s.sidebar_collapsed {
        col()
            .w_full()
            .center()
            .gap(10.0)
            .child(icon(&icons::LOGO, 34.0).color(rgba(p.accent)).a11y_hidden())
            .child(icon_btn(
                IconBtn {
                    key: "sidebar-toggle".into(),
                    label: "Развернуть боковую панель",
                    glyph: &icons::SIDEBAR,
                    size: 16.0,
                    box_size: 36.0,
                    fg: rgba(p.text_2),
                    hover_bg: rgba(p.bg_hover),
                },
                |s| s.sidebar_collapsed = !s.sidebar_collapsed,
            ))
    } else {
        row()
            .w_full()
            .h(44.0)
            .px(4.0)
            .justify_between()
            .center_y()
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(
                        icon(&icons::LOGO, 44.0)
                            .color(rgba(p.accent.with_alpha(if s.boot_done { 255 } else { 0 })))
                            .a11y_hidden(),
                    )
                    .child(
                        text("RustCloud")
                            .font(rune::TextStyle::new(16.0, 680.0).lh(20.0).tracking(-0.32))
                            .color(rgba(p.text_1)),
                    ),
            )
            .child(icon_btn(
                IconBtn {
                    key: "sidebar-toggle".into(),
                    label: "Свернуть боковую панель",
                    glyph: &icons::SIDEBAR,
                    size: 15.0,
                    box_size: 26.0,
                    fg: rgba(p.text_2),
                    hover_bg: rgba(p.bg_hover),
                },
                |s| s.sidebar_collapsed = !s.sidebar_collapsed,
            ))
    };
    bar = bar.child(brand_row);

    // Primary nav.
    let mut nav = col().w_full().gap(4.0);
    if s.sidebar_collapsed {
        nav = nav.center();
    }
    let nav = nav
        .child(nav_item(
            s,
            p,
            "nav-home",
            "Главная",
            &icons::HOME,
            Route::Home,
        ))
        .child(nav_item(
            s,
            p,
            "nav-trends",
            "Тренды",
            &icons::TRENDS,
            Route::Trends,
        ))
        .child(nav_item(
            s,
            p,
            "nav-feed",
            "Лента",
            &icons::FEED,
            Route::Feed,
        ))
        .child(nav_item(
            s,
            p,
            "nav-library",
            "Библиотека",
            &icons::LIBRARY,
            Route::Library,
        ))
        .child(nav_item(
            s,
            p,
            "nav-track",
            "Сейчас играет",
            &icons::DISC,
            Route::Track,
        ));
    bar = bar.child(nav);

    // Playlists list when expanded.
    if !s.sidebar_collapsed {
        let mut pls = col().w_full().gap(2.0).child(
            row()
                .w_full()
                .px(10.0)
                .pb(4.0)
                .justify_between()
                .center_y()
                .child(
                    text("Ваша медиатека")
                        .font(ty::CAPTION_MEDIUM)
                        .color(rgba(p.text_3)),
                )
                .child(icon_btn(
                    IconBtn {
                        key: "sb-create-pl".into(),
                        label: "Создать плейлист",
                        glyph: &icons::PLUS,
                        size: 13.0,
                        box_size: 24.0,
                        fg: rgba(p.text_3),
                        hover_bg: rgba(p.bg_hover),
                    },
                    |s| s.open_create_playlist(),
                )),
        );
        if !s.playlists.is_empty() {
            for (i, pl) in s.playlists.iter().take(8).enumerate() {
                let pl_clone = pl.clone();
                pls = pls.child(
                    row()
                        .key(format!("pl-live-{i}"))
                        .role("button")
                        .label(pl.title.clone())
                        .focusable(true)
                        .w_full()
                        .h(32.0)
                        .px(10.0)
                        .gap(10.0)
                        .center_y()
                        .radius(radius::MD)
                        .hover(rgba(p.bg_hover))
                        .on_press(move |s: &mut State| s.open_playlist(&pl_clone))
                        .child(el().size(8.0, 8.0).radius(2.5).fill(hex(pl.color_hex)))
                        .child(
                            text(pl.title.clone())
                                .font(ty::UI_COMPACT)
                                .color(rgba(p.text_2))
                                .single_line()
                                .truncate_fade()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(
                            text(format!("{}", pl.track_count))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_3)),
                        ),
                );
            }
        } else if s.cmd_tx.is_none() {
            for (i, pl) in DEMO_PLAYLISTS.iter().enumerate() {
                pls = pls.child(
                    row()
                        .key(format!("pl-{i}"))
                        .role("button")
                        .label(pl.name)
                        .focusable(true)
                        .w_full()
                        .h(32.0)
                        .px(10.0)
                        .gap(10.0)
                        .center_y()
                        .radius(radius::MD)
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| s.navigate(Route::Library))
                        .child(el().size(8.0, 8.0).radius(2.5).fill(hex(pl.color_hex)))
                        .child(
                            text(pl.name)
                                .font(ty::UI_COMPACT)
                                .color(rgba(p.text_2))
                                .grow(1.0),
                        )
                        .child(
                            text(format!("{}", pl.count))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_3)),
                        ),
                );
            }
        }
        bar = bar.child(pls);
    }

    bar = bar.child(el().grow(1.0));

    // Compact update progress strip + profile card above Settings when expanded.
    let mut footer = col().w_full().gap(8.0);
    if !s.sidebar_collapsed
        && let Some(ref upd) = s.update_info
        && s.update_minimized
    {
        let pct = (s.update_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
        let label = if s.update_ready_path.is_some() {
            format!("v{} готова к установке", upd.version)
        } else if s.update_downloading {
            format!("v{} · {}%", upd.version, pct)
        } else {
            format!("Доступна v{}", upd.version)
        };
        let mut strip = col()
            .key("sidebar-update-strip")
            .role("button")
            .label("Открыть окно обновления")
            .focusable(true)
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(6.0)
            .radius(radius::MD)
            .fill(rgba(p.accent_soft))
            .border(0.5, rgba(p.accent.with_alpha(90)))
            .hover(rgba(p.accent.with_alpha(48)))
            .on_press(|s: &mut State| {
                s.update_minimized = false;
                s.update_modal_open = true;
            })
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        text(label)
                            .font(ty::CAPTION_MEDIUM)
                            .color(rgba(p.accent))
                            .single_line()
                            .truncate_fade(),
                    )
                    .child(
                        icon(&icons::DOWNLOAD, 12.0)
                            .color(rgba(p.accent))
                            .a11y_hidden(),
                    ),
            );
        if s.update_downloading {
            strip = strip.child(
                el().w_full()
                    .h(4.0)
                    .radius(2.0)
                    .fill(rgba(p.bg_active))
                    .child(
                        el().w((192.0 * s.update_progress.clamp(0.0, 1.0)).max(6.0))
                            .h(4.0)
                            .radius(2.0)
                            .fill(rgba(p.accent)),
                    ),
            );
        }
        footer = footer.child(strip);
    }
    if !s.sidebar_collapsed
        && let Some(ref prof) = s.profile
    {
        let av_img = s.artwork_for(prof.avatar_url.as_deref());
        let bn_img = s.artwork_for(prof.banner_url.as_deref());
        let initial = prof
            .username
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "U".to_owned());
        let banner_bg = if let Some(img) = bn_img {
            el().w_full()
                .h(42.0)
                .radius(radius::MD)
                .clip_rounded(radius::MD)
                .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
        } else {
            el().w_full()
                .h(42.0)
                .fill(rgba(p.accent_soft))
                .border(0.5, rgba(p.accent.with_alpha(52)))
        };
        let avatar_el = if let Some(img) = av_img {
            el().size(34.0, 34.0)
                .radius(17.0)
                .border(2.0, rgba(p.bg_elevated))
                .clip_rounded(17.0)
                .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
        } else {
            el().size(34.0, 34.0)
                .radius(17.0)
                .fill(rgba(p.accent))
                .border(2.0, rgba(p.bg_elevated))
                .center()
                .child(
                    text(initial)
                        .font(ty::CAPTION_MEDIUM)
                        .color(rgba(p.accent_ink)),
                )
        };
        footer = footer.child(
            col()
                .key("sidebar-profile-card")
                .role("button")
                .label("Профиль аккаунта")
                .focusable(true)
                .w_full()
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .clip_rounded(radius::LG)
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State| {
                    if let Some(ref prof) = s.profile.clone()
                        && prof.id > 0
                    {
                        s.open_artist(prof.id, &prof.username);
                    } else {
                        s.settings_section = SettingsSection::Account;
                        s.navigate(Route::Settings);
                    }
                })
                .child(banner_bg)
                .child(
                    row()
                        .w_full()
                        .px(10.0)
                        .pb(10.0)
                        .pt(6.0)
                        .gap(8.0)
                        .center_y()
                        .child(avatar_el)
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child({
                                    let mut name_row = row().gap(5.0).center_y().min_w(0.0).child(
                                        text(prof.username.clone())
                                            .font(ty::CAPTION_MEDIUM)
                                            .color(rgba(p.text_1))
                                            .single_line()
                                            .truncate_fade(),
                                    );
                                    if let Some(tier) = s.role_for(prof.id) {
                                        name_row = name_row.child(role_badge(tier, p, 12.0));
                                    }
                                    name_row
                                })
                                .child(
                                    text(format!(
                                        "{} подп. · {} треков",
                                        prof.followers, prof.tracks_count
                                    ))
                                    .font(ty::MICRO)
                                    .color(rgba(p.text_3))
                                    .single_line()
                                    .truncate_fade(),
                                ),
                        ),
                ),
        );
    }

    if s.sidebar_collapsed {
        footer = footer.center();
    }
    bar.child(footer.child(nav_item(
        s,
        p,
        "nav-settings",
        "Настройки",
        &icons::SETTINGS,
        Route::Settings,
    )))
}

fn nav_item(
    s: &State,
    p: Palette,
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    target: Route,
) -> El {
    let active = s.route == target;
    let mut item = row()
        .key(key)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .gap(10.0)
        .center_y()
        .radius(radius::MD)
        .fill(rgba(if active {
            p.bg_active
        } else {
            p.bg_shell.with_alpha(0)
        }))
        .hover(rgba(p.bg_hover))
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.navigate(target);
            tx.blur();
        });

    if s.sidebar_collapsed {
        item = item.size(36.0, 36.0).center();
    } else {
        item = item.w_full().h(34.0).px(10.0);
    }

    item = item.child(
        icon(glyph, 16.0)
            .color(rgba(if active { p.accent } else { p.text_2 }))
            .a11y_hidden(),
    );

    if !s.sidebar_collapsed {
        item = item.child(
            text(label)
                .font(if active { ty::UI_MEDIUM } else { ty::UI })
                .color(rgba(if active { p.text_1 } else { p.text_2 }))
                .a11y_hidden(),
        );
    }
    item
}

fn canvas(s: &State, p: Palette) -> El {
    let inner = if s.route == Route::Settings {
        el().grow(1.0)
            .min_h(0.0)
            .w_full()
            .child(settings_shell(s, p))
    } else if s.route == Route::Feed {
        el().grow(1.0)
            .min_h(0.0)
            .w_full()
            .px(28.0)
            .pt(8.0)
            .pb(24.0)
            .child(feed_content(s, p))
    } else {
        let body = match s.route {
            Route::Onboarding | Route::Home => home_content(s, p),
            Route::Trends => trends_content(s, p),
            Route::Feed => feed_content(s, p),
            Route::Library => library_content(s, p),
            Route::Playlist => playlist_content(s, p),
            Route::Artist => artist_content(s, p),
            Route::Track => track_content(s, p),
            Route::Settings => unreachable!(),
        };
        el().grow(1.0).min_h(0.0).w_full().child(
            col()
                .key("viewport")
                .w_full()
                .h_full()
                .scroll(ScrollSpec::default())
                .clip_fade(0.0, 0.0, 0.0, 96.0)
                .px(28.0)
                .pt(8.0)
                .pb(118.0)
                .gap(26.0)
                .motion(motion::SETTLE)
                .child(body),
        )
    };

    col()
        .key("canvas")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_canvas))
        .border(0.5, rgba(p.line_strong))
        .clip_rounded(radius::CANVAS)
        .shadow(6.0, 20.0, rgba(p.shadow_panel))
        .child(topbar(s, p))
        .child(inner)
}

fn window_controls(p: Palette) -> El {
    row()
        .gap(4.0)
        .center_y()
        .child(
            el().key("win-min")
                .role("button")
                .label("Свернуть окно")
                .size(28.0, 28.0)
                .radius(radius::SM)
                .center()
                .hover(rgba(p.text_1.with_alpha(18)))
                .on_press(|_s: &mut State, tx: &mut Tx| tx.minimize())
                .child(
                    icon(&icons::WIN_MIN, 12.0)
                        .color(rgba(p.text_2))
                        .a11y_hidden(),
                ),
        )
        .child(
            el().key("win-max")
                .role("button")
                .label("Развернуть окно")
                .size(28.0, 28.0)
                .radius(radius::SM)
                .center()
                .hover(rgba(p.text_1.with_alpha(18)))
                .on_press(|_s: &mut State, tx: &mut Tx| tx.toggle_maximized())
                .child(
                    icon(&icons::WIN_MAX, 12.0)
                        .color(rgba(p.text_2))
                        .a11y_hidden(),
                ),
        )
        .child(
            el().key("win-close")
                .role("button")
                .label("Закрыть окно")
                .size(28.0, 28.0)
                .radius(radius::SM)
                .center()
                .hover(hex(0xDC2626))
                .on_press(|_s: &mut State, tx: &mut Tx| tx.close_window())
                .child(
                    icon(&icons::WIN_CLOSE, 12.0)
                        .color(rgba(p.text_2))
                        .a11y_hidden(),
                ),
        )
}

/// Quiet top header: navigation arrows, command-palette search trigger, avatar, and custom window controls.
/// Intentionally zero telemetry clutter (`60Hz`, `Opus 160k`, RAM) per `rustcloud-design-craft`.
fn topbar(s: &State, p: Palette) -> El {
    let can_back = s.can_go_back();
    let can_fwd = s.can_go_forward();
    row()
        .key("topbar")
        .w_full()
        .h(52.0)
        .pl(16.0)
        .pr(10.0)
        .justify_between()
        .center_y()
        .window_drag()
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(icon_btn(
                    IconBtn {
                        key: "nav-back".into(),
                        label: "Назад (Mouse 4)",
                        glyph: &icons::BACK,
                        size: 15.0,
                        box_size: 28.0,
                        fg: rgba(if can_back { p.text_1 } else { p.text_3 }),
                        hover_bg: rgba(p.bg_hover),
                    },
                    |s| {
                        s.go_back();
                    },
                ))
                .child(icon_btn(
                    IconBtn {
                        key: "nav-fwd".into(),
                        label: "Вперёд (Mouse 5)",
                        glyph: &icons::FORWARD,
                        size: 15.0,
                        box_size: 28.0,
                        fg: rgba(if can_fwd { p.text_1 } else { p.text_3 }),
                        hover_bg: rgba(p.bg_hover),
                    },
                    |s| {
                        s.go_forward();
                    },
                )),
        )
        .child(
            row()
                .key("search-trigger")
                .role("button")
                .label("Поиск треков, артистов, плейлистов")
                .focusable(true)
                .w(420.0)
                .h(34.0)
                .pl(12.0)
                .pr(6.0)
                .gap(8.0)
                .center_y()
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.palette_open = true;
                    tx.focus_when_shown("palette-search", false);
                })
                .child(
                    icon(&icons::SEARCH, 14.0)
                        .color(rgba(p.text_3))
                        .a11y_hidden(),
                )
                .child(
                    text("Поиск треков, артистов, плейлистов или URL...")
                        .font(ty::UI)
                        .color(rgba(p.text_3))
                        .grow(1.0)
                        .a11y_hidden(),
                )
                .child(
                    el().px(6.0)
                        .py(3.0)
                        .radius(radius::SM)
                        .fill(rgba(p.bg_canvas))
                        .border(0.5, rgba(p.line_subtle))
                        .child(text("Ctrl K").font(ty::MONO_MICRO).color(rgba(p.text_3))),
                ),
        )
        .child(row().w(280.0).h(34.0).justify_end().center_y().child(
            if let Some(t) = s.toasts.last() {
                let age = (s.clock_secs - t.created_at).max(0.0);
                let rem = (t.expires_at - s.clock_secs).max(0.0);
                let fade_in = (age / 0.18).clamp(0.0, 1.0) as f32;
                let fade_out = (rem / 0.24).clamp(0.0, 1.0) as f32;
                let vis = (fade_in * fade_out).clamp(0.0, 1.0);
                let ease_in = 1.0 - (1.0 - fade_in).powi(3);
                let slide_y = (1.0 - ease_in) * -8.0;
                let a = |base: u8| ((base as f32) * vis).round().clamp(0.0, 255.0) as u8;
                let fg = if t.is_error {
                    hex_alpha(0xEF4444, a(255))
                } else {
                    rgba(p.status_ok.with_alpha(a(255)))
                };
                let glyph = if t.is_error {
                    &icons::CLOSE
                } else {
                    &icons::CHECK
                };
                row()
                    .key("topbar-toast-slot")
                    .w_full()
                    .h(34.0)
                    .absolute(0.0, slide_y)
                    .justify_end()
                    .center_y()
                    .child(
                        row()
                            .max_w(272.0)
                            .h(30.0)
                            .px(10.0)
                            .gap(7.0)
                            .center_y()
                            .radius(radius::LG)
                            .fill(rgba(p.bg_dock.with_alpha(a(238))))
                            .border(0.5, rgba(p.line_subtle.with_alpha(a(36))))
                            .shadow(0.0, 6.0, hex_alpha(0x000000, a(110)))
                            .child(icon(glyph, 12.0).color(fg).a11y_hidden())
                            .child(
                                text(t.message.clone())
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_1.with_alpha(a(255))))
                                    .single_line()
                                    .truncate_fade(),
                            ),
                    )
            } else {
                el().key("topbar-toast-empty").w(1.0)
            },
        ))
}

fn home_content(s: &State, p: Palette) -> El {
    let recent_source = if !s.recent_tracks.is_empty() {
        &s.recent_tracks
    } else {
        &s.tracks
    };
    let card_sq = 196.0;

    // 1. Continue listening / Recently played (2x2 equal-width grid).
    let mut qp_rows = col().w_full().gap(10.0);
    for pair in (0..recent_source.len().min(4))
        .collect::<Vec<_>>()
        .chunks(2)
    {
        let mut r = row().w_full().gap(10.0);
        for &idx in pair {
            let tr = &recent_source[idx];
            let active = s.current_track().id == tr.id;
            let cover = s.artwork_for(tr.artwork_url.as_deref());
            r = r.child(quick_pick_tile(
                p,
                QuickPickSpec {
                    idx,
                    track: tr,
                    active,
                    playing: s.playing,
                    marquee_offset: if active {
                        compute_marquee_offset(&tr.title, s.clock_secs, !s.auto_eco)
                    } else {
                        0.0
                    },
                    cover,
                },
            ));
        }
        qp_rows = qp_rows.child(r);
    }

    // 2. Mixed for you (square 1:1 cards from /mixed-selections with horizontal scroll so covers never shrink).
    let mut mixes_row = row().gap(16.0);
    if !s.home_mixes.is_empty() {
        for (i, mix) in s.home_mixes.iter().take(10).enumerate() {
            let first = mix.first_track.clone();
            let active = first
                .as_ref()
                .is_some_and(|ft| s.current_track().id == ft.id);
            let cover = s.artwork_for(mix.artwork_url.as_deref());
            let bg_art = if let Some(img) = cover {
                el().size(card_sq, card_sq)
                    .radius(radius::XL)
                    .clip_rounded(radius::XL)
                    .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
            } else {
                track_art(mix.bg_hex, card_sq, radius::XL, None)
            };
            let first_for_card = mix.clone();
            let mix_tracks_play = mix.tracks.clone();
            let _ = first_for_card;
            mixes_row = mixes_row.child(
                col()
                    .key(format!("mix-{i}"))
                    .w(card_sq)
                    .gap(8.0)
                    .radius(radius::XL)
                    .child(
                        el().size(card_sq, card_sq)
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
                                        text(mix.tag.clone())
                                            .font(ty::MICRO)
                                            .color(Color::WHITE.alpha(0.95)),
                                    ),
                            )
                            .child(el().absolute(card_sq - 44.0, card_sq - 44.0).child(
                                circle_play_btn(
                                    p,
                                    format!("mix-play-{i}"),
                                    active && s.playing,
                                    active,
                                    34.0,
                                    move |s| {
                                        if let Some(ref ft) = first {
                                            if s.current_track().id == ft.id {
                                                s.toggle_playing();
                                            } else if !mix_tracks_play.is_empty() {
                                                s.play_list(mix_tracks_play.clone(), 0, false);
                                            } else {
                                                s.play_track_obj(ft.clone(), false);
                                            }
                                        }
                                    },
                                ),
                            )),
                    )
                    .child(
                        col()
                            .w(card_sq)
                            .gap(2.0)
                            .child(
                                text(mix.title.clone())
                                    .font(ty::UI_MEDIUM)
                                    .color(rgba(p.text_1))
                                    .single_line()
                                    .truncate_fade(),
                            )
                            .child(
                                text(mix.subtitle.clone())
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .single_line()
                                    .truncate_fade(),
                            ),
                    ),
            );
        }
    } else {
        for (i, mix) in DEMO_MIXES.iter().enumerate() {
            let len = s.tracks.len().max(1);
            let target = i % len;
            let is_active = s.active_track == target;
            mixes_row = mixes_row.child(
                col()
                    .key(format!("mix-{i}"))
                    .w(card_sq)
                    .min_w(card_sq)
                    .gap(8.0)
                    .radius(radius::XL)
                    .child(mix_cover(
                        p,
                        mix,
                        card_sq,
                        is_active,
                        s.playing,
                        i,
                        s.tracks
                            .get(target)
                            .and_then(|t| s.artwork_for(t.artwork_url.as_deref())),
                    ))
                    .child(
                        col()
                            .gap(2.0)
                            .child(
                                text(mix.title)
                                    .font(ty::UI_MEDIUM)
                                    .color(rgba(p.text_1))
                                    .single_line()
                                    .truncate_fade(),
                            )
                            .child(
                                text(mix.subtitle)
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .single_line()
                                    .truncate_fade(),
                            ),
                    ),
            );
        }
    }

    // 3. Based on your likes / Related stations shelf.
    let related_source = if !s.related_tracks.is_empty() {
        &s.related_tracks
    } else {
        &s.tracks
    };
    let mut related_row = row().gap(16.0);
    for (i, tr) in related_source.iter().take(16).enumerate() {
        let tr_play = tr.clone();
        let active = s.current_track().id == tr.id;
        related_row = related_row.child(
            col()
                .key(format!("rel-{i}"))
                .w(card_sq)
                .gap(8.0)
                .radius(radius::XL)
                .child(
                    el().size(card_sq, card_sq)
                        .radius(radius::XL)
                        .fill(hex(tr.art_hex))
                        .border(0.5, Color::WHITE.alpha(0.14))
                        .clip_rounded(radius::XL)
                        .child(track_art(
                            tr.art_hex,
                            card_sq,
                            radius::XL,
                            s.artwork_for(tr.artwork_url.as_deref()),
                        ))
                        .child(el().absolute(card_sq - 44.0, card_sq - 44.0).child(
                            circle_play_btn(
                                p,
                                format!("rel-play-{i}"),
                                active && s.playing,
                                active,
                                34.0,
                                move |s| {
                                    if s.current_track().id == tr_play.id {
                                        s.toggle_playing();
                                    } else {
                                        s.play_track_obj(tr_play.clone(), false);
                                    }
                                },
                            ),
                        )),
                )
                .child(
                    col()
                        .w(card_sq)
                        .gap(2.0)
                        .child(
                            text(tr.title.clone())
                                .font(ty::UI_MEDIUM)
                                .color(rgba(if active { p.accent } else { p.text_1 }))
                                .single_line()
                                .truncate_fade(),
                        )
                        .child(
                            text(tr.artist.clone())
                                .font(ty::CAPTION)
                                .color(rgba(p.text_2))
                                .single_line()
                                .truncate_fade(),
                        ),
                ),
        );
    }

    // Yandex Music-style personal wave banner + mood/scenario chips.
    let mut wave_chips = row().gap(6.0).center_y();
    for mood in WaveMood::ALL {
        let active = s.wave_mood == mood;
        wave_chips = wave_chips.child(
            el().key(format!("wave-{}", mood.label()))
                .role("button")
                .label(mood.label())
                .checked(active)
                .focusable(true)
                .h(28.0)
                .px(11.0)
                .radius(radius::MD)
                .center()
                .fill(rgba(if active { p.accent } else { p.bg_canvas }))
                .border(0.5, rgba(if active { p.accent } else { p.line_subtle }))
                .hover(rgba(if active { p.accent_hover } else { p.bg_hover }))
                .on_press(move |s: &mut State| s.start_wave(mood))
                .child(
                    text(mood.label())
                        .font(ty::CAPTION_MEDIUM)
                        .color(rgba(if active { p.accent_ink } else { p.text_2 }))
                        .a11y_hidden(),
                ),
        );
    }
    let wave_hero = row()
        .key("my-wave-card")
        .w_full()
        .padding(18.0)
        .gap(18.0)
        .center_y()
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_resume))
        .border(0.5, rgba(p.accent.with_alpha(72)))
        .child(circle_play_btn(
            p,
            "my-wave-play",
            s.playing && s.wave_active,
            true,
            46.0,
            |s| s.toggle_wave_hero(),
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(
                            text(s.wave_mood.label())
                                .font(ty::HERO_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            text("Персональный поток по вашим вкусам")
                                .font(ty::CAPTION)
                                .color(rgba(p.text_2)),
                        )
                        .child(icon_btn(
                            IconBtn {
                                key: "my-wave-refresh".into(),
                                label: "Обновить волну",
                                glyph: &icons::REFRESH,
                                size: 14.0,
                                box_size: 26.0,
                                fg: rgba(p.text_2),
                                hover_bg: rgba(p.bg_hover),
                            },
                            |s| s.start_wave(s.wave_mood),
                        )),
                )
                .child(wave_chips),
        );

    col()
        .w_full()
        .gap(22.0)
        .child(
            text(greeting_text(s.auth_user.as_deref()))
                .font(ty::STAGE_TITLE)
                .color(rgba(p.text_1)),
        )
        .child(wave_hero)
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text("Продолжить прослушивание")
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            el().key("home-history-link")
                                .role("button")
                                .label("Открыть историю прослушиваний")
                                .focusable(true)
                                .h(24.0)
                                .px(8.0)
                                .radius(radius::SM)
                                .center_y()
                                .hover(rgba(p.bg_hover))
                                .on_press(|s: &mut State| s.open_history())
                                .child(
                                    row()
                                        .h_full()
                                        .gap(4.0)
                                        .center_y()
                                        .child(
                                            text("История прослушиваний")
                                                .font(ty::CAPTION)
                                                .color(rgba(p.text_2))
                                                .a11y_hidden(),
                                        )
                                        .child(
                                            icon(&icons::FORWARD, 11.0)
                                                .color(rgba(p.text_3))
                                                .a11y_hidden(),
                                        ),
                                ),
                        ),
                )
                .child(qp_rows),
        )
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text("Собрано для вас")
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            text("Обновляется каждый день")
                                .font(ty::CAPTION)
                                .color(rgba(p.text_3)),
                        ),
                )
                .child(home_carousel(
                    "mix-carousel",
                    mixes_row,
                    card_sq + 16.0,
                    |s| &mut s.mix_carousel,
                    |s, hit| {
                        if !s.home_mixes.is_empty() {
                            if let Some(m) = s.home_mixes.get(hit).cloned() {
                                s.open_mix(m);
                            }
                        } else if hit < DEMO_MIXES.len() && !s.tracks.is_empty() {
                            s.play_track(hit % s.tracks.len(), true);
                        }
                    },
                )),
        )
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(
                    text("Похоже на ваши лайки")
                        .font(ty::SECTION_TITLE)
                        .color(rgba(p.text_1)),
                )
                .child(home_carousel(
                    "rel-carousel",
                    related_row,
                    card_sq + 16.0,
                    |s| &mut s.rel_carousel,
                    |s, hit| {
                        let picked = if !s.related_tracks.is_empty() {
                            s.related_tracks.get(hit).cloned()
                        } else {
                            s.tracks.get(hit).cloned()
                        };
                        if let Some(tr) = picked {
                            s.play_track_obj(tr, true);
                        }
                    },
                )),
        )
}

/// Native GPU-composited horizontal carousel: true `scroll_edge_fade` mask, seamless inertia fling
/// via `scroll_to_instant` / `tx.fling`, plus native trackpad and Shift+wheel support.
fn home_carousel(
    key: &'static str,
    strip: El,
    stride: f32,
    drag_state: impl Fn(&mut State) -> &mut crate::state::CarouselDrag + Copy + 'static,
    on_click_card: impl Fn(&mut State, usize) + 'static,
) -> El {
    el().key(key)
        .w_full()
        .h(252.0)
        .scroll_x()
        .scroll_edge_fade(44.0)
        .on_scroll_offset_state(move |s: &mut State, pos, tx| {
            let st = drag_state(s);
            st.scroll_x = pos.offset[0];
            st.max_scroll = pos.max[0];
            tx.live_only();
        })
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            let now = crate::state::mono_secs();
            let st = drag_state(s);
            match d.phase {
                Phase::Down => {
                    st.on_down(d.x, now);
                    tx.live_only();
                }
                Phase::Move => {
                    let target = st.on_move(d.x, now);
                    tx.scroll_to_instant(key, target, 0.0);
                    tx.live_only();
                }
                Phase::Up => {
                    let vel_x = st.release_vel(now);
                    if let Some((is_click, val)) = st.on_up(d.x, now, d.cancelled()) {
                        if is_click {
                            let hit = (val / stride).floor().max(0.0) as usize;
                            on_click_card(s, hit);
                        } else {
                            if vel_x.abs() > 40.0 {
                                tx.fling(key, [vel_x, 0.0]);
                            }
                            tx.live_only();
                        }
                    } else {
                        tx.live_only();
                    }
                }
            }
        })
        .child(strip)
}

fn stage_track_row(
    s: &State,
    p: Palette,
    key_prefix: &str,
    idx: usize,
    tr: &UiTrack,
    list: &[UiTrack],
    remove_pl_id: Option<u64>,
) -> El {
    let active = s.current_track().id == tr.id;
    let playing_row = active && s.playing;
    let tr_id = tr.id;
    let artist_id = tr.artist_id;
    let artist_name = tr.artist.clone();
    let list_row = list.to_vec();
    let list_btn = list.to_vec();

    let artist_el: El = if let Some(aid) = artist_id {
        el().role("button")
            .label(format!("Открыть артиста {artist_name}"))
            .focusable(true)
            .on_press(move |s: &mut State| s.open_artist(aid, &artist_name))
            .child(
                text(tr.artist.clone())
                    .font(ty::CAPTION)
                    .color(rgba(p.text_2))
                    .single_line()
                    .truncate_fade(),
            )
    } else {
        text(tr.artist.clone())
            .font(ty::CAPTION)
            .color(rgba(p.text_2))
            .single_line()
            .truncate_fade()
    };

    row()
        .key(format!("{key_prefix}-{idx}"))
        .role("button")
        .label(tr.title.clone())
        .focusable(true)
        .h(s.density.row_height())
        .w_full()
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(radius::LG)
        .fill(rgba(if active {
            p.accent_soft
        } else {
            p.bg_canvas.with_alpha(0)
        }))
        .border(
            if active { 0.5 } else { 0.0 },
            if active {
                rgba(p.accent.with_alpha(84))
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(rgba(p.bg_hover))
        .on_press(move |s: &mut State| s.play_list(list_row.clone(), idx, false))
        .child(
            text(format!("{:02}", idx + 1))
                .font(ty::MONO_DATA)
                .color(rgba(if active { p.accent } else { p.text_3 }))
                .w(22.0),
        )
        .child(circle_play_btn(
            p,
            format!("{key_prefix}-play-{idx}"),
            playing_row,
            active,
            28.0,
            move |s| {
                if active {
                    s.toggle_playing();
                } else {
                    s.play_list(list_btn.clone(), idx, false);
                }
            },
        ))
        .child(track_art(
            tr.art_hex,
            34.0,
            radius::MD,
            s.artwork_for(tr.artwork_url.as_deref()),
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(tr.title.clone())
                        .font(ty::UI_MEDIUM)
                        .color(rgba(if active { p.accent } else { p.text_1 }))
                        .single_line()
                        .truncate_fade(),
                )
                .child(artist_el),
        )
        .child(mini_waveform(
            p,
            tr.id as u32,
            if active { s.progress } else { 0.0 },
            active,
        ))
        .child(
            text(tr.plays.clone())
                .font(ty::MONO_MICRO)
                .color(rgba(p.text_3))
                .w(48.0),
        )
        .child(icon_btn(
            IconBtn {
                key: format!("{key_prefix}-like-{idx}"),
                label: "Нравится",
                glyph: if tr.liked {
                    &icons::HEART_FILL
                } else {
                    &icons::HEART_LINE
                },
                size: 14.0,
                box_size: 28.0,
                fg: rgba(if tr.liked { p.accent } else { p.text_3 }),
                hover_bg: rgba(p.bg_elevated),
            },
            move |s| s.toggle_like_id(tr_id),
        ))
        .child(if let Some(pid) = remove_pl_id {
            let tr_rm = tr.clone();
            icon_btn(
                IconBtn {
                    key: format!("{key_prefix}-rm-{idx}"),
                    label: "Убрать из плейлиста",
                    glyph: &icons::TRASH,
                    size: 13.0,
                    box_size: 26.0,
                    fg: rgba(p.text_3),
                    hover_bg: rgba(p.bg_elevated),
                },
                move |s| s.remove_track_from_playlist(pid, &tr_rm),
            )
        } else {
            el().w(0.0).a11y_hidden()
        })
        .child(
            text(format_duration(tr.duration_sec))
                .font(ty::MONO_DATA)
                .color(rgba(p.text_2))
                .w(42.0),
        )
}

fn square_release_card(s: &State, p: Palette, key: String, pl: &UiPlaylist, size: f32) -> El {
    let cover = s.artwork_for(pl.artwork_url.as_deref());
    let pl_clone = pl.clone();
    col()
        .key(key)
        .role("button")
        .label(pl.title.clone())
        .focusable(true)
        .w(size)
        .gap(8.0)
        .hover(rgba(p.bg_hover))
        .radius(radius::XL)
        .on_press(move |s: &mut State| s.open_playlist(&pl_clone))
        .child(track_art(pl.color_hex, size, radius::XL, cover))
        .child(
            col()
                .w(size)
                .gap(2.0)
                .child(
                    text(pl.title.clone())
                        .font(ty::CAPTION_MEDIUM)
                        .color(rgba(p.text_1))
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(format!("{} треков", pl.track_count))
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_3))
                        .single_line(),
                ),
        )
}

fn hero_play_pill(
    p: Palette,
    key: &'static str,
    label: &'static str,
    playing: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(36.0)
        .px(18.0)
        .gap(8.0)
        .center_y()
        .radius(18.0)
        .fill(rgba(p.accent))
        .hover(rgba(p.accent_hover))
        .motion(motion::SNAPPY)
        .on_press(on_press)
        .child(
            icon(if playing { &icons::PAUSE } else { &icons::PLAY }, 13.0)
                .color(rgba(p.accent_ink))
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(ty::UI_MEDIUM)
                .color(rgba(p.accent_ink))
                .a11y_hidden(),
        )
}

fn artist_content(s: &State, p: Palette) -> El {
    let Some(ref artist) = s.active_artist else {
        return trends_content(s, p);
    };
    let avatar = s.artwork_for(artist.avatar_url.as_deref());
    let banner = s.artwork_for(artist.banner_url.as_deref());
    let accent = artist.accent_hex;
    let first_list = if s.artist_tab == ArtistTab::Popular && !artist.popular_tracks.is_empty() {
        artist.popular_tracks.clone()
    } else {
        artist.tracks.clone()
    };
    let play_list = first_list.clone();
    let is_artist_playing = first_list.iter().any(|t| t.id == s.current_track().id) && s.playing;

    let avatar_el = if let Some(img) = avatar {
        el().size(136.0, 136.0)
            .radius(68.0)
            .fill(hex_alpha(accent, 42))
            .border(1.0, Color::WHITE.alpha(0.18))
            .clip_rounded(68.0)
            .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
    } else {
        el().size(136.0, 136.0)
            .radius(68.0)
            .fill(hex_alpha(accent, 46))
            .border(1.0, Color::WHITE.alpha(0.18))
            .center()
            .child(
                el().size(100.0, 100.0)
                    .radius(50.0)
                    .border(1.0, hex_alpha(accent, 110))
                    .center()
                    .child(
                        icon(&icons::USER, 48.0)
                            .color(hex_alpha(accent, 220))
                            .a11y_hidden(),
                    ),
            )
    };

    let mut meta_parts = vec![
        format!("{} подписчиков", format_compact(artist.followers)),
        format!("{} треков", artist.track_count),
    ];
    if let Some(ref city) = artist.city {
        meta_parts.push(city.clone());
    }

    let hero_inner = row()
        .w_full()
        .padding(24.0)
        .gap(24.0)
        .center_y()
        .child(avatar_el)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .child({
                    let mut name_row = row().gap(8.0).center_y().min_w(0.0).child(
                        text(artist.username.clone())
                            .font(ty::STAGE_TITLE)
                            .color(rgba(p.text_1))
                            .single_line()
                            .truncate_fade(),
                    );
                    if let Some(tier) = s.role_for(artist.id) {
                        name_row = name_row.child(role_badge(tier, p, 18.0));
                    }
                    name_row
                })
                .child(
                    text(meta_parts.join("  ·  "))
                        .font(ty::MONO_DATA)
                        .color(rgba(p.text_2))
                        .single_line(),
                )
                .child({
                    let artist_id = artist.id;
                    let is_self = s.profile.as_ref().is_some_and(|pr| pr.id == artist_id);
                    let is_following = s.followed_artist_ids.contains(&artist_id);
                    let mut actions = row().pt(6.0).gap(10.0).center_y().child(hero_play_pill(
                        p,
                        "artist-play-btn",
                        if is_artist_playing {
                            "Пауза"
                        } else {
                            "Слушать"
                        },
                        is_artist_playing,
                        move |s| {
                            if is_artist_playing {
                                s.toggle_playing();
                            } else if !play_list.is_empty() {
                                s.play_list(play_list.clone(), 0, false);
                            }
                        },
                    ));
                    if !is_self {
                        actions = actions.child(
                            el().key("artist-follow-btn")
                                .role("button")
                                .label(if is_following {
                                    "Отписаться от артиста"
                                } else {
                                    "Подписаться на артиста"
                                })
                                .focusable(true)
                                .px(16.0)
                                .h(36.0)
                                .radius(18.0)
                                .center()
                                .fill(rgba(if is_following {
                                    p.accent_soft
                                } else {
                                    p.bg_elevated
                                }))
                                .border(
                                    0.75,
                                    rgba(if is_following {
                                        p.accent
                                    } else {
                                        p.line_strong
                                    }),
                                )
                                .hover(rgba(p.bg_hover))
                                .on_press(move |s: &mut State| s.toggle_follow_artist(artist_id))
                                .child(
                                    text(if is_following {
                                        "Вы подписаны"
                                    } else {
                                        "Подписаться"
                                    })
                                    .font(ty::CAPTION_MEDIUM)
                                    .color(rgba(if is_following { p.accent } else { p.text_1 }))
                                    .a11y_hidden(),
                                ),
                        );
                    }
                    actions
                }),
        );

    let mut hero = el()
        .key("artist-hero")
        .w_full()
        .radius(radius::CANVAS)
        .fill(hex_alpha(accent, 28))
        .border(0.75, hex_alpha(accent, 66))
        .clip_rounded(radius::CANVAS);
    if let Some(bn) = banner {
        hero = hero
            .child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(bn.pixels(), rune::SurfaceFit::Fill),
            )
            .child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.56)),
            );
    }
    let hero = hero.child(hero_inner);

    let tab_labels: Vec<&str> = ArtistTab::ALL.iter().map(|t| t.label()).collect();
    let sel_idx = ArtistTab::ALL
        .iter()
        .position(|t| *t == s.artist_tab)
        .unwrap_or(0);
    let tabs = segmented(p, "artist-tabs", &tab_labels, sel_idx, 102.0, |s, i| {
        if let Some(tab) = ArtistTab::ALL.get(i).copied() {
            s.artist_tab = tab;
        }
    });

    let mut page = col()
        .key("artist-page")
        .w_full()
        .gap(20.0)
        .child(hero)
        .child(tabs);

    if artist.loading && first_list.is_empty() && artist.playlists.is_empty() {
        return page.child(
            text("Загрузка профиля артиста...")
                .font(ty::BODY)
                .color(rgba(p.text_3)),
        );
    }

    match s.artist_tab {
        ArtistTab::Tracks | ArtistTab::Popular => {
            let mut rows = col().w_full().gap(2.0);
            if first_list.is_empty() {
                rows = rows.child(
                    text("Треки этого артиста пока не загружены.")
                        .font(ty::BODY)
                        .color(rgba(p.text_3)),
                );
            } else {
                for (idx, tr) in first_list.iter().take(12).enumerate() {
                    rows = rows.child(stage_track_row(s, p, "art-row", idx, tr, &first_list, None));
                }
            }
            page = page.child(rows);

            if !artist.playlists.is_empty() {
                let mut cards = row().w_full().gap(16.0);
                for (i, pl) in artist.playlists.iter().take(6).enumerate() {
                    cards =
                        cards.child(square_release_card(s, p, format!("art-pl-{i}"), pl, 156.0));
                }
                page = page.child(
                    col()
                        .w_full()
                        .gap(12.0)
                        .child(
                            text("Плейлисты и альбомы")
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(cards),
                );
            }
        }
        ArtistTab::Playlists => {
            if artist.playlists.is_empty() {
                page = page.child(
                    text("У артиста нет публичных плейлистов.")
                        .font(ty::BODY)
                        .color(rgba(p.text_3)),
                );
            } else {
                let mut cards = row().w_full().gap(16.0).wrap();
                for (i, pl) in artist.playlists.iter().enumerate() {
                    cards = cards.child(square_release_card(
                        s,
                        p,
                        format!("art-pl-tab-{i}"),
                        pl,
                        160.0,
                    ));
                }
                page = page.child(cards);
            }
        }
    }
    page
}

fn playlist_content(s: &State, p: Palette) -> El {
    let Some(ref mix) = s.active_mix else {
        return trends_content(s, p);
    };
    let cover = s.artwork_for(mix.artwork_url.as_deref());
    let first = mix.first_track.clone();
    let mix_tracks_all = mix.tracks.clone();
    let mix_tracks_shuf = mix.tracks.clone();
    let total_sec: u32 = mix.tracks.iter().map(|t| t.duration_sec).sum();
    let total_label = if total_sec >= 3600 {
        format!("{} ч {} мин", total_sec / 3600, (total_sec % 3600) / 60)
    } else {
        format!("{} мин", (total_sec / 60).max(1))
    };
    let is_mix_playing = mix.tracks.iter().any(|t| t.id == s.current_track().id) && s.playing;

    let owner_el: El = if let Some(oid) = mix.owner_id {
        let name = mix.subtitle.clone();
        el().role("button")
            .label(format!("Открыть артиста {name}"))
            .focusable(true)
            .on_press(move |s: &mut State| s.open_artist(oid, &name))
            .child(
                text(format!(
                    "{}  ·  {} треков  ·  {total_label}",
                    mix.subtitle,
                    mix.tracks.len()
                ))
                .font(ty::MONO_DATA)
                .color(rgba(p.text_2)),
            )
    } else {
        text(format!(
            "{}  ·  {} треков  ·  {total_label}",
            mix.subtitle,
            mix.tracks.len()
        ))
        .font(ty::MONO_DATA)
        .color(rgba(p.text_2))
    };

    let hero = row()
        .key("playlist-hero")
        .w_full()
        .padding(24.0)
        .gap(24.0)
        .center_y()
        .radius(radius::CANVAS)
        .fill(hex_alpha(mix.accent_hex, 30))
        .border(0.75, hex_alpha(mix.accent_hex, 72))
        .clip_rounded(radius::CANVAS)
        .child(track_art(mix.bg_hex, 168.0, radius::XL, cover))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .child(
                    row().child(
                        el().px(8.0)
                            .py(3.0)
                            .radius(radius::SM)
                            .fill(hex_alpha(mix.accent_hex, 46))
                            .child(
                                text(mix.tag.clone())
                                    .font(ty::MICRO)
                                    .color(hex_alpha(mix.accent_hex, 240)),
                            ),
                    ),
                )
                .child(
                    text(mix.title.clone())
                        .font(ty::STAGE_TITLE)
                        .color(rgba(p.text_1))
                        .single_line()
                        .truncate_fade(),
                )
                .child(owner_el)
                .child(
                    row()
                        .pt(8.0)
                        .gap(10.0)
                        .center_y()
                        .child(hero_play_pill(
                            p,
                            "mix-view-play",
                            if is_mix_playing {
                                "Пауза"
                            } else {
                                "Слушать"
                            },
                            is_mix_playing,
                            move |s| {
                                if is_mix_playing {
                                    s.toggle_playing();
                                } else if !mix_tracks_all.is_empty() {
                                    s.play_list(mix_tracks_all.clone(), 0, false);
                                } else if let Some(ref ft) = first {
                                    s.play_track_obj(ft.clone(), false);
                                }
                            },
                        ))
                        .child(
                            el().key("pl-shuffle-btn")
                                .role("button")
                                .label("Перемешать плейлист")
                                .focusable(true)
                                .size(36.0, 36.0)
                                .radius(18.0)
                                .center()
                                .fill(Color::WHITE.alpha(0.06))
                                .border(0.75, rgba(p.line_strong))
                                .hover(rgba(p.bg_hover))
                                .on_press(move |s: &mut State| {
                                    s.shuffle = !s.shuffle;
                                    if !mix_tracks_shuf.is_empty() {
                                        s.play_list(mix_tracks_shuf.clone(), 0, false);
                                    }
                                })
                                .child(
                                    icon(&icons::SHUFFLE, 14.0)
                                        .color(rgba(if s.shuffle { p.accent } else { p.text_1 }))
                                        .a11y_hidden(),
                                ),
                        ),
                ),
        );

    let is_local_pl = mix.tag == "Локальный";
    let has_plays = mix.tracks.iter().any(|t| !t.plays.is_empty());
    let mut header = row()
        .w_full()
        .px(12.0)
        .pb(6.0)
        .gap(12.0)
        .center_y()
        .child(text("#").font(ty::MONO_MICRO).color(rgba(p.text_3)).w(22.0))
        .child(el().w(28.0))
        .child(el().w(34.0))
        .child(
            text("Название")
                .font(ty::CAPTION_MEDIUM)
                .color(rgba(p.text_3))
                .grow(1.0),
        )
        .child(
            text("Волна")
                .font(ty::CAPTION_MEDIUM)
                .color(rgba(p.text_3))
                .w(104.0),
        )
        .child(
            text(if has_plays { "Просл." } else { "" })
                .font(ty::CAPTION_MEDIUM)
                .color(rgba(p.text_3))
                .w(48.0),
        )
        .child(el().w(28.0));
    if is_local_pl {
        header = header.child(el().w(26.0));
    }
    header = header.child(
        text("Время")
            .font(ty::CAPTION_MEDIUM)
            .color(rgba(p.text_3))
            .w(42.0),
    );

    let mut rows = col().w_full().gap(2.0);
    if mix.tracks.is_empty() {
        rows = rows.child(
            text("В этом плейлисте пока нет доступных треков.")
                .font(ty::BODY)
                .color(rgba(p.text_3)),
        );
    } else {
        let remove_pl_id = (mix.tag == "Локальный")
            .then(|| {
                s.playlists
                    .iter()
                    .find(|pl| {
                        pl.id
                            .is_some_and(|id| id >= crate::backend::LOCAL_PLAYLIST_ID_BASE)
                            && pl.title == mix.title
                    })
                    .and_then(|pl| pl.id)
            })
            .flatten();
        for (idx, tr) in mix.tracks.iter().enumerate() {
            rows = rows.child(stage_track_row(
                s,
                p,
                "mix-row",
                idx,
                tr,
                &mix.tracks,
                remove_pl_id,
            ));
        }
    }

    col()
        .key("playlist-page")
        .w_full()
        .gap(18.0)
        .child(hero)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(header)
                .child(el().w_full().h(0.5).fill(rgba(p.line_subtle)))
                .child(rows),
        )
}

fn trends_content(s: &State, p: Palette) -> El {
    let mut chips = row().gap(6.0).center_y();
    for g in Genre::ALL {
        let active = s.genre == g;
        chips = chips.child(
            el().key(format!("genre-{}", g.label()))
                .role("button")
                .label(g.label())
                .checked(active)
                .focusable(true)
                .h(28.0)
                .px(11.0)
                .radius(radius::MD)
                .center()
                .fill(rgba(if active { p.accent } else { p.bg_elevated }))
                .border(0.5, rgba(if active { p.accent } else { p.line_subtle }))
                .hover(rgba(if active { p.accent_hover } else { p.bg_hover }))
                .on_press(move |s: &mut State| s.set_genre(g))
                .child(
                    text(g.label())
                        .font(ty::CAPTION_MEDIUM)
                        .color(rgba(if active { p.accent_ink } else { p.text_2 }))
                        .a11y_hidden(),
                ),
        );
    }

    let mut trending_list = col().w_full().gap(2.0);
    if s.trends_loading {
        let pulse = if s.auto_eco {
            0.0_f32
        } else {
            ((s.clock_secs as f32 * 2.8).sin() * 0.5 + 0.5) * 14.0
        };
        let sk_a = (18.0 + pulse).round().clamp(14.0, 40.0) as u8;
        let sk_sub = (12.0 + pulse * 0.6).round().clamp(10.0, 28.0) as u8;
        let row_h = s.density.row_height();
        for i in 0..16usize {
            let tw = 190.0 + ((i * 67) % 180) as f32;
            let aw = 100.0 + ((i * 41) % 90) as f32;
            trending_list = trending_list.child(
                row()
                    .key(format!("trend-skel-{i}"))
                    .w_full()
                    .h(row_h)
                    .px(10.0)
                    .gap(12.0)
                    .center_y()
                    .radius(radius::MD)
                    .child(
                        el().w(22.0)
                            .h(10.0)
                            .radius(3.0)
                            .fill(rgba(p.text_1.with_alpha(sk_sub))),
                    )
                    .child(
                        el().size(28.0, 28.0)
                            .radius(14.0)
                            .fill(rgba(p.text_1.with_alpha(sk_sub))),
                    )
                    .child(
                        el().size(36.0, 36.0)
                            .radius(radius::SM)
                            .fill(rgba(p.text_1.with_alpha(sk_a))),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(6.0)
                            .child(
                                el().w(tw)
                                    .h(11.0)
                                    .radius(4.0)
                                    .fill(rgba(p.text_1.with_alpha(sk_a))),
                            )
                            .child(
                                el().w(aw)
                                    .h(9.0)
                                    .radius(3.0)
                                    .fill(rgba(p.text_1.with_alpha(sk_sub))),
                            ),
                    )
                    .child(
                        el().w(104.0)
                            .h(14.0)
                            .radius(3.0)
                            .fill(rgba(p.text_1.with_alpha(sk_sub))),
                    )
                    .child(
                        el().w(44.0)
                            .h(10.0)
                            .radius(3.0)
                            .fill(rgba(p.text_1.with_alpha(sk_sub))),
                    )
                    .child(
                        el().size(14.0, 14.0)
                            .radius(7.0)
                            .fill(rgba(p.text_1.with_alpha(sk_sub))),
                    )
                    .child(
                        el().w(40.0)
                            .h(10.0)
                            .radius(3.0)
                            .fill(rgba(p.text_1.with_alpha(sk_sub))),
                    ),
            );
        }
    } else {
        for (idx, tr) in s.tracks.iter().enumerate() {
            if s.cmd_tx.is_none() && s.genre != Genre::All && tr.genre != s.genre {
                continue;
            }
            trending_list = trending_list.child(track_row(
                p,
                TrackRowSpec {
                    key_prefix: "trend",
                    idx,
                    track: tr,
                    active: s.current_track().id == tr.id,
                    playing: s.playing,
                    liked: s.is_liked(idx),
                    row_h: s.density.row_height(),
                    progress: s.progress,
                    cover: s.artwork_for(tr.artwork_url.as_deref()),
                },
            ));
        }
    }

    col()
        .w_full()
        .gap(18.0)
        .child(
            col()
                .gap(4.0)
                .child(text("Тренды").font(ty::STAGE_TITLE).color(rgba(p.text_1)))
                .child(
                    text("Актуальные чарты SoundCloud · недоступные треки скрыты.")
                        .font(ty::BODY)
                        .color(rgba(p.text_2)),
                ),
        )
        .child(chips)
        .child(trending_list)
}

fn feed_content(s: &State, p: Palette) -> El {
    let tab_idx = usize::from(s.feed_tab == FeedTab::Following);
    let items = s.active_feed_list();
    let header = row().w_full().justify_between().center_y().child(
        row()
            .gap(16.0)
            .center_y()
            .child(text("Лента").font(ty::STAGE_TITLE).color(rgba(p.text_1)))
            .child(segmented(
                p,
                "feed-tab-seg",
                &["Рекомендации", "Подписки"],
                tab_idx,
                118.0,
                |s, i| {
                    s.set_feed_tab(if i == 0 {
                        FeedTab::Recommended
                    } else {
                        FeedTab::Following
                    });
                },
            )),
    );

    if items.is_empty() {
        let is_loading = s.feed_tab == FeedTab::Recommended && s.feed_rec_loading;
        let msg = if is_loading {
            "Загружаем рекомендации…"
        } else if s.feed_tab == FeedTab::Following && s.auth_user.is_none() {
            "Войдите в SoundCloud, чтобы видеть ленту подписок"
        } else if s.feed_tab == FeedTab::Recommended {
            "Лайкните пару треков, чтобы собрать персональную ленту"
        } else {
            "В подписках пока нет треков"
        };
        let mut empty = col()
            .key("feed-empty")
            .w_full()
            .grow(1.0)
            .padding(36.0)
            .gap(14.0)
            .center()
            .radius(radius::CANVAS)
            .fill(rgba(p.bg_elevated))
            .border(0.5, rgba(p.line_subtle))
            .child(text(msg).font(ty::UI_MEDIUM).color(rgba(p.text_2)));
        if !is_loading {
            empty = empty.child(pill_btn(
                p,
                "feed-open-trends",
                "Открыть тренды",
                true,
                34.0,
                |s| s.navigate(Route::Trends),
            ));
        }
        return col().w_full().h_full().gap(16.0).child(header).child(empty);
    }

    let idx = s.feed_cursor.min(items.len() - 1);
    let tr = &items[idx];
    let tid = tr.id;
    let is_preview_this = s.feed_preview_track_id == tid;
    let is_preview_playing = is_preview_this && s.feed_preview_playing;
    let (snip_start_r, snip_end_r) = State::feed_snippet_window(tr.duration_sec);
    let preview_dur = if is_preview_this && s.feed_preview_dur_sec > 0.5 {
        s.feed_preview_dur_sec
    } else {
        tr.duration_sec.max(1) as f32
    };
    let snip_lo_s = (snip_start_r * preview_dur).clamp(0.0, preview_dur);
    let snip_hi_s =
        (snip_end_r * preview_dur).clamp(snip_lo_s + 1.0, preview_dur.max(snip_lo_s + 1.0));
    let snip_len_s = (snip_hi_s - snip_lo_s).max(1.0);
    let preview_pos = if is_preview_this {
        s.feed_preview_pos_sec.clamp(snip_lo_s, snip_hi_s)
    } else {
        snip_lo_s
    };
    let snip_elapsed_s = (preview_pos - snip_lo_s).clamp(0.0, snip_len_s);
    let snip_prog = (snip_elapsed_s / snip_len_s).clamp(0.0, 1.0);
    let liked = tr.liked || s.liked_tracks.iter().any(|t| t.id == tid);
    let disliked = s.is_disliked(tid);
    let tr_for_pl = tr.clone();
    let share_url = tr.permalink_url.clone();
    let share_sec = preview_pos.round() as u32;

    // Measure live container width and use fixed 2px bar + 2px gap (same math as dock-wave)
    // so spacing stays razor-uniform at every window size.
    let feed_bars_count = if s.feed_wave_w > 28.0 {
        ((s.feed_wave_w - 4.0 + 2.0) / 4.0)
            .floor()
            .clamp(24.0, 200.0) as usize
    } else {
        118
    };
    let custom_wf: Option<Vec<f32>> = if is_preview_this {
        if s.waveform == WaveformStyle::Fft
            && !s.auto_eco
            && let Some(ref bands) = s.feed_live_fft
        {
            Some(map_fft_bars(bands, feed_bars_count))
        } else {
            s.feed_preview_waveform.as_ref().map(|wf| {
                let n = wf.len();
                let lo = ((snip_start_r * n as f32).floor() as usize).min(n.saturating_sub(1));
                let hi = ((snip_end_r * n as f32).ceil() as usize).clamp(lo + 1, n);
                wf[lo..hi].to_vec()
            })
        }
    } else {
        None
    };

    let avail_h = if s.feed_stage_h > 200.0 {
        s.feed_stage_h
    } else {
        700.0
    };
    let stage_h = (avail_h - 4.0).clamp(430.0, 840.0);
    let fade_band = (stage_h * 0.09).clamp(34.0, 74.0);
    let card_h = (stage_h - fade_band * 1.65).clamp(356.0, 660.0);
    let card_w = (card_h * 0.62).clamp(276.0, 408.0);
    let cover_s = (card_h * 0.34).clamp(112.0, 206.0);
    let slot_gap = 14.0_f32;
    let slot_stride = card_h + slot_gap;
    let center_y = (stage_h - card_h) * 0.5;
    let build_card_el = |item: &UiTrack, is_current_card: bool, y_off: f32, alpha_mul: f32| -> El {
        let item_id = item.id;
        let item_pal = feed_palette_for(s, item.artwork_url.as_deref(), item.art_hex);
        let playing_here = is_current_card && is_preview_playing;
        let item_for_full = item.clone();
        let vis_a = |base: u8| ((base as f32) * alpha_mul.clamp(0.0, 1.0)).round() as u8;
        let mut c = col()
            .w(card_w)
            .h(card_h)
            .absolute(0.0, y_off)
            .justify_between()
            .radius(22.0)
            .fill(rgba(p.bg_elevated.with_alpha(vis_a(255))))
            .border(0.7, hex_alpha(item_pal[0], vis_a(120)))
            .clip_rounded(22.0);
        for layer in bg_layers_for_palette(s, item_pal, false) {
            c = c.child(layer);
        }

        let top_bar = row().w_full().px(20.0).pt(18.0).child(
            row()
                .w_full()
                .h(3.0)
                .radius(2.0)
                .fill(hex_alpha(0xFFFFFF, vis_a(48)))
                .clip_rounded(2.0)
                .child(
                    el().h(3.0)
                        .grow(if is_current_card {
                            snip_prog.max(0.001)
                        } else {
                            0.001
                        })
                        .radius(2.0)
                        .fill(rgba(p.accent.with_alpha(vis_a(255)))),
                )
                .child(el().h(3.0).grow(if is_current_card {
                    (1.0 - snip_prog).max(0.001)
                } else {
                    1.0
                })),
        );

        let mut cover = el()
            .key(format!("feed-art-{item_id}"))
            .role("button")
            .label(if playing_here {
                "Пауза отрывка"
            } else {
                "Запустить отрывок"
            })
            .size(cover_s, cover_s)
            .radius(16.0)
            .clip_rounded(16.0)
            .border(0.6, hex_alpha(0xFFFFFF, vis_a(44)))
            .on_press(|s: &mut State| s.toggle_feed_preview())
            .child(track_art(
                item_pal[0],
                cover_s,
                16.0,
                s.artwork_for(item.artwork_url.as_deref()),
            ));
        if is_current_card && !playing_here {
            cover = cover.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(rgba(p.bg_shell.with_alpha(110)))
                    .center()
                    .a11y_hidden()
                    .child(
                        el().size(52.0, 52.0)
                            .radius(26.0)
                            .fill(rgba(p.bg_elevated.with_alpha(225)))
                            .border(0.5, rgba(p.line_strong))
                            .center()
                            .child(icon(&icons::PLAY, 18.0).color(rgba(p.text_1))),
                    ),
            );
        }

        let wave_el = if is_current_card {
            col()
                .w_full()
                .gap(6.0)
                .child(
                    el().w_full()
                        .min_w(0.0)
                        .clip_rounded(0.0)
                        .on_layout(|s: &mut State, r: [f32; 4]| {
                            if r[2] > 24.0 && (s.feed_wave_w - r[2]).abs() > 0.5 {
                                s.feed_wave_w = r[2];
                            }
                        })
                        .child(waveform_scrubber(
                            p,
                            WaveSpec {
                                key: "feed-wave",
                                bars_count: feed_bars_count,
                                bar_w: 2.0,
                                fixed_gap: Some(2.0),
                                seed: item_id as u32,
                                custom_bars: custom_wf.as_deref(),
                                height: 38.0,
                                progress: snip_prog,
                                style: s.waveform,
                                comments: &[],
                                duration_sec: snip_len_s.round() as u32,
                                interactive: true,
                            },
                        )),
                )
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text(format_duration(snip_elapsed_s.round() as u32))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.accent)),
                        )
                        .child(
                            text(format_duration(snip_len_s.round() as u32))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_2)),
                        ),
                )
        } else {
            el().h(58.0)
        };

        let bottom_scrim = col()
            .w_full()
            .px(24.0)
            .pt(20.0)
            .pb(22.0)
            .gap(12.0)
            .fill(hex_alpha(0x0A0A0C, vis_a(218)))
            .child(
                row().w_full().child(
                    el().px(9.0)
                        .py(3.0)
                        .radius(5.0)
                        .fill(rgba(p.accent_soft.with_alpha(vis_a(34))))
                        .border(0.5, rgba(p.accent.with_alpha(vis_a(110))))
                        .child(
                            text(item.genre.label().to_uppercase())
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.accent.with_alpha(vis_a(255)))),
                        ),
                ),
            )
            .child(
                col()
                    .w_full()
                    .gap(4.0)
                    .child(
                        text(item.title.clone())
                            .font(ty::STAGE_TITLE)
                            .color(rgba(p.text_1.with_alpha(vis_a(255))))
                            .single_line()
                            .truncate_fade(),
                    )
                    .child(
                        text(format!(
                            "{} · {} просл. · {} лайков",
                            item.artist, item.plays, item.likes
                        ))
                        .font(ty::CAPTION)
                        .color(rgba(p.text_2.with_alpha(vis_a(255))))
                        .single_line()
                        .truncate_fade(),
                    ),
            )
            .child(wave_el)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .child(
                        el().key("feed-preview-toggle")
                            .role("button")
                            .label(if playing_here {
                                "Пауза"
                            } else {
                                "Играть отрывок"
                            })
                            .size(40.0, 40.0)
                            .min_w(40.0)
                            .radius(20.0)
                            .fill(rgba(p.bg_elevated))
                            .border(0.5, rgba(p.line_strong))
                            .hover(rgba(p.bg_hover))
                            .center()
                            .on_press(|s: &mut State| s.toggle_feed_preview())
                            .child(
                                icon(
                                    if playing_here {
                                        &icons::PAUSE
                                    } else {
                                        &icons::PLAY
                                    },
                                    15.0,
                                )
                                .color(rgba(p.text_1))
                                .a11y_hidden(),
                            ),
                    )
                    .child(
                        el().key("feed-play-full")
                            .role("button")
                            .label("Слушать полностью")
                            .grow(1.0)
                            .h(40.0)
                            .radius(20.0)
                            .fill(rgba(p.accent))
                            .hover(rgba(p.accent_hover))
                            .center()
                            .on_press(move |s: &mut State| s.play_feed_full(item_for_full.clone()))
                            .child(
                                row()
                                    .gap(8.0)
                                    .center_y()
                                    .child(
                                        icon(&icons::PLAY, 14.0)
                                            .color(rgba(p.accent_ink))
                                            .a11y_hidden(),
                                    )
                                    .child(
                                        text("Слушать полностью")
                                            .font(ty::UI_SEMIBOLD)
                                            .color(rgba(p.accent_ink))
                                            .a11y_hidden(),
                                    ),
                            ),
                    ),
            );

        c.child(top_bar)
            .child(el().grow(1.0).w_full().center().child(cover))
            .child(bottom_scrim)
    };

    // Continuous vertical scrolling viewport: previous card peeks from top, active card
    // sits dead-center, next card peeks from bottom, both dissolving via GPU edge fade.
    let anim_t = if s.feed_prev_card.is_some() {
        ((s.clock_secs - s.feed_anim_started_at) / 0.30).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let anim_e = 1.0 - (1.0 - anim_t).powi(3);
    let dir = f32::from(s.feed_anim_dir);
    let scroll_shift = if s.feed_prev_card.is_some() && anim_t < 1.0 {
        dir * (1.0 - anim_e) * slot_stride
    } else {
        0.0
    };
    let active_y = center_y + scroll_shift;
    let prev_peek_item = (items.len() > 1).then(|| &items[(idx + items.len() - 1) % items.len()]);
    let next_peek_item = (items.len() > 1).then(|| &items[(idx + 1) % items.len()]);

    let mut card_stage = el()
        .key("feed-card-stage")
        .w(card_w)
        .min_w(card_w)
        .h(stage_h)
        .clip_rounded(0.0)
        // Rune `clip_fade` order is `(left, top, right, bottom)`.
        .clip_fade(0.0, fade_band, 0.0, fade_band);
    if let Some(prev_it) = prev_peek_item {
        let prev_el = build_card_el(prev_it, false, active_y - slot_stride, 0.72)
            .on_press(|s: &mut State| s.step_feed(-1));
        card_stage = card_stage.child(prev_el);
    }
    if let Some(next_it) = next_peek_item {
        let next_el = build_card_el(next_it, false, active_y + slot_stride, 0.72)
            .on_press(|s: &mut State| s.step_feed(1));
        card_stage = card_stage.child(next_el);
    }
    if let Some(ref prev_tr) = s.feed_prev_card
        && anim_t < 1.0
    {
        let out_y = center_y - dir * anim_e * slot_stride;
        card_stage = card_stage.child(build_card_el(prev_tr, false, out_y, 1.0 - anim_e * 0.45));
    }
    card_stage = card_stage.child(build_card_el(tr, true, active_y, 1.0));
    let card_stack = col().center().child(card_stage);

    let rail_btn = |key: String,
                    label: String,
                    glyph: &'static Icon,
                    active: bool,
                    on_press: Box<dyn Fn(&mut State)>| {
        col()
            .gap(4.0)
            .center()
            .child(
                el().key(key)
                    .role("button")
                    .label(label.clone())
                    .size(44.0, 44.0)
                    .min_w(44.0)
                    .radius(22.0)
                    .fill(rgba(if active { p.accent_soft } else { p.bg_elevated }))
                    .border(0.5, rgba(if active { p.accent } else { p.line_subtle }))
                    .hover(rgba(p.bg_hover))
                    .center()
                    .on_press(move |s: &mut State| on_press(s))
                    .child(
                        icon(glyph, 16.0)
                            .color(rgba(if active { p.accent } else { p.text_2 }))
                            .a11y_hidden(),
                    ),
            )
            .child(text(label).font(ty::MICRO).color(rgba(if active {
                p.text_1
            } else {
                p.text_2
            })))
    };

    let rail = col()
        .gap(12.0)
        .center()
        .child(rail_btn(
            "feed-like".to_owned(),
            if liked {
                "Лайк".to_owned()
            } else {
                tr.likes.clone()
            },
            if liked {
                &icons::HEART_FILL
            } else {
                &icons::HEART_LINE
            },
            liked,
            Box::new(move |s| s.toggle_like_id(tid)),
        ))
        .child(rail_btn(
            "feed-dislike".to_owned(),
            "Скрыть".to_owned(),
            &icons::THUMBS_DOWN,
            disliked,
            Box::new(move |s| {
                s.toggle_dislike(tid);
                s.step_feed(1);
            }),
        ))
        .child(rail_btn(
            "feed-pl-add".to_owned(),
            "Плейлист".to_owned(),
            &icons::PLAYLIST_ADD,
            false,
            Box::new(move |s| s.open_add_to_playlist(tr_for_pl.clone())),
        ))
        .child(rail_btn(
            "feed-mix".to_owned(),
            "Микс".to_owned(),
            &icons::RADIO,
            false,
            Box::new(move |s| s.start_mix_from_track(tid)),
        ))
        .child(rail_btn(
            "feed-share".to_owned(),
            "Ссылка".to_owned(),
            &icons::SHARE,
            false,
            Box::new(move |s| s.share_track(share_url.clone(), share_sec)),
        ))
        .child(
            row()
                .gap(4.0)
                .pt(6.0)
                .center_y()
                .child(
                    el().key("feed-prev-btn")
                        .role("button")
                        .label("Предыдущий трек")
                        .size(30.0, 30.0)
                        .radius(15.0)
                        .fill(rgba(p.bg_elevated))
                        .border(0.5, rgba(p.line_subtle))
                        .hover(rgba(p.bg_hover))
                        .center()
                        .on_press(|s: &mut State| s.step_feed(-1))
                        .child(
                            icon(&icons::CHEVRON_UP, 14.0)
                                .color(rgba(p.text_2))
                                .a11y_hidden(),
                        ),
                )
                .child(
                    el().key("feed-next-btn")
                        .role("button")
                        .label("Следующий трек")
                        .size(30.0, 30.0)
                        .radius(15.0)
                        .fill(rgba(p.bg_elevated))
                        .border(0.5, rgba(p.line_subtle))
                        .hover(rgba(p.bg_hover))
                        .center()
                        .on_press(|s: &mut State| s.step_feed(1))
                        .child(
                            icon(&icons::CHEVRON_DOWN, 14.0)
                                .color(rgba(p.text_1))
                                .a11y_hidden(),
                        ),
                ),
        );

    // Approved Variant C right panel: Artist card + real SoundCloud comments.
    let artist_id_opt = tr.artist_id;
    let is_self_artist =
        artist_id_opt.is_some() && s.profile.as_ref().map(|pr| pr.id) == artist_id_opt;
    let is_following = artist_id_opt.is_some_and(|aid| s.followed_artist_ids.contains(&aid));
    let artist_name_open = tr.artist.clone();
    let mut artist_row = row()
        .w_full()
        .gap(14.0)
        .center_y()
        .child(
            el().size(52.0, 52.0)
                .min_w(52.0)
                .radius(26.0)
                .fill(rgba(p.accent_soft))
                .border(0.6, rgba(p.accent.with_alpha(120)))
                .center()
                .child(icon(&icons::USER, 20.0).color(rgba(p.text_1))),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    el().role("button")
                        .label(format!("Открыть артиста {}", tr.artist))
                        .on_press(move |s: &mut State| {
                            if let Some(aid) = artist_id_opt {
                                s.open_artist(aid, &artist_name_open);
                            }
                        })
                        .child(
                            text(tr.artist.clone())
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1))
                                .single_line()
                                .truncate_fade(),
                        ),
                )
                .child(
                    text(format!("{} · {} просл.", tr.genre.label(), tr.plays))
                        .font(ty::CAPTION)
                        .color(rgba(p.text_2))
                        .single_line()
                        .truncate_fade(),
                ),
        );
    if let Some(aid) = artist_id_opt
        && !is_self_artist
    {
        artist_row = artist_row.child(pill_btn(
            p,
            "feed-follow-btn",
            if is_following {
                "Вы подписаны"
            } else {
                "Подписаться"
            },
            false,
            32.0,
            move |s| s.toggle_follow_artist(aid),
        ));
    }

    let artist_card = col()
        .key("feed-artist-card")
        .w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(16.0)
        .fill(rgba(p.bg_elevated))
        .border(0.5, rgba(p.line_subtle))
        .clip_rounded(16.0)
        .child(artist_row)
        .child(
            text("Подбирается по вашим лайкам и истории прослушиваний.")
                .font(ty::CAPTION)
                .color(rgba(p.text_3))
                .w_full()
                .min_w(0.0),
        );

    let mut comments_list = col()
        .key("feed-comments-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .gap(8.0);
    if s.feed_comments.is_empty() {
        comments_list = comments_list.child(
            text("Комментариев к этому треку пока нет.")
                .font(ty::CAPTION)
                .color(rgba(p.text_3)),
        );
    } else {
        for (ci, cm) in s.feed_comments.iter().enumerate() {
            let safe_body: String = cm
                .body
                .split_whitespace()
                .map(|w| {
                    if w.chars().count() > 28 {
                        let mut cut: String = w.chars().take(28).collect();
                        cut.push('…');
                        cut
                    } else {
                        w.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            comments_list = comments_list.child(
                row()
                    .key(format!("feed-cm-{ci}"))
                    .w_full()
                    .padding(12.0)
                    .gap(10.0)
                    .radius(12.0)
                    .fill(rgba(p.bg_canvas))
                    .border(0.5, rgba(p.line_subtle))
                    .clip_rounded(12.0)
                    .child(
                        el().size(28.0, 28.0)
                            .min_w(28.0)
                            .radius(14.0)
                            .fill(hex_alpha(cm.color_hex, 210))
                            .center()
                            .child(icon(&icons::USER, 12.0).color(hex(0xFFFFFF))),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(3.0)
                            .clip_rounded(0.0)
                            .child(
                                row()
                                    .w_full()
                                    .justify_between()
                                    .center_y()
                                    .child(
                                        text(cm.author.clone())
                                            .font(ty::UI_MEDIUM)
                                            .color(rgba(p.text_1))
                                            .single_line()
                                            .truncate_fade(),
                                    )
                                    .child(
                                        text(format_duration(cm.timestamp_sec))
                                            .font(ty::MONO_MICRO)
                                            .color(rgba(p.accent)),
                                    ),
                            )
                            .child(
                                text(safe_body)
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .w_full()
                                    .min_w(0.0),
                            ),
                    ),
            );
        }
    }

    let comments_card = col()
        .key("feed-comments-card")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(20.0)
        .gap(14.0)
        .radius(16.0)
        .fill(rgba(p.bg_elevated))
        .border(0.5, rgba(p.line_subtle))
        .clip_rounded(16.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&icons::COMMENT, 15.0).color(rgba(p.accent)))
                .child(
                    text("Комментарии")
                        .font(ty::SECTION_TITLE)
                        .color(rgba(p.text_1)),
                ),
        )
        .child(comments_list);

    let side_panel = col()
        .grow(1.0)
        .max_w(420.0)
        .min_w(220.0)
        .h(stage_h)
        .gap(16.0)
        .child(artist_card)
        .child(comments_card);

    col().w_full().h_full().gap(12.0).child(header).child(
        el().key("feed-wheel-zone")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .on_layout(|s: &mut State, r: [f32; 4]| {
                if r[3] > 180.0 && (s.feed_stage_h - r[3]).abs() > 1.0 {
                    s.feed_stage_h = r[3];
                }
            })
            .scroll(ScrollSpec::default())
            .on_scroll_offset_state(|s: &mut State, pos, tx| {
                let now = s.clock_secs;
                if pos.offset[1] > 18.0 && (now - s.feed_last_wheel_at) > 0.36 {
                    s.feed_last_wheel_at = now;
                    s.step_feed(1);
                    tx.scroll_to_instant("feed-wheel-zone", 0.0, 0.0);
                }
                tx.live_only();
            })
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .h(stage_h)
                    .px(8.0)
                    .gap(18.0)
                    .center()
                    .child(card_stack)
                    .child(rail)
                    .child(side_panel),
            ),
    )
}

fn library_content(s: &State, p: Palette) -> El {
    let live = s.cmd_tx.is_some();
    let is_local_tab = s.likes_tab == LikesTab::Local;
    let is_offline_tab = s.likes_tab == LikesTab::Offline;
    let is_history_tab = s.likes_tab == LikesTab::History;
    let source_likes: &[crate::backend::UiTrack] = if is_history_tab {
        &s.history_tracks
    } else if is_offline_tab {
        &s.offline_tracks
    } else if is_local_tab {
        &s.local_liked_tracks
    } else if !s.liked_tracks.is_empty() || live {
        &s.liked_tracks
    } else {
        &s.tracks
    };
    let liked_count = if is_history_tab {
        s.history_tracks.len()
    } else if is_offline_tab {
        s.offline_tracks.len()
    } else if is_local_tab {
        s.local_liked_tracks.len()
    } else if !s.liked_tracks.is_empty() || live {
        s.liked_tracks.len()
    } else {
        s.tracks.iter().filter(|t| t.liked).count()
    };
    let mut rows = col().w_full().gap(2.0);
    if source_likes.is_empty() && (live || is_history_tab || is_offline_tab) {
        rows = rows.child(
            el().key("lib-likes-empty")
                .w_full()
                .padding(20.0)
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .child(
                    text(if is_history_tab {
                        "История прослушивания пока пуста."
                    } else if is_offline_tab {
                        "Сохранённых офлайн треков пока нет."
                    } else if is_local_tab {
                        "Локальных лайков пока нет."
                    } else if s.auth_user.is_some() {
                        "В SoundCloud пока нет лайкнутых треков."
                    } else {
                        "Войдите в аккаунт SoundCloud для загрузки лайков."
                    })
                    .font(ty::BODY)
                    .color(rgba(p.text_2)),
                ),
        );
    } else {
        for (idx, tr) in source_likes.iter().enumerate() {
            if !live
                && !is_local_tab
                && !is_offline_tab
                && !is_history_tab
                && s.liked_tracks.is_empty()
                && !s.is_liked(idx)
            {
                continue;
            }
            rows = rows.child(track_row(
                p,
                TrackRowSpec {
                    key_prefix: "lib",
                    idx,
                    track: tr,
                    active: s.current_track().id == tr.id,
                    playing: s.playing,
                    liked: if is_history_tab || is_offline_tab {
                        tr.liked
                    } else {
                        true
                    },
                    row_h: s.density.row_height(),
                    progress: s.progress,
                    cover: s.artwork_for(tr.artwork_url.as_deref()),
                },
            ));
        }
    }

    let pl_count = if !s.playlists.is_empty() || live {
        s.playlists.len()
    } else {
        DEMO_PLAYLISTS.len()
    };
    let mut pl_grid = row().w_full().gap(12.0).child(
        col()
            .key("lib-pl-offline")
            .role("button")
            .label("Сохранённые офлайн")
            .focusable(true)
            .grow(1.0)
            .min_w(0.0)
            .padding(14.0)
            .gap(10.0)
            .radius(radius::LG)
            .fill(rgba(if is_offline_tab {
                p.accent_soft
            } else {
                p.bg_elevated
            }))
            .border(
                0.5,
                rgba(if is_offline_tab {
                    p.accent
                } else {
                    p.line_subtle
                }),
            )
            .hover(rgba(p.bg_hover))
            .on_press(|s: &mut State| s.likes_tab = LikesTab::Offline)
            .child(
                el().size(44.0, 44.0)
                    .radius(radius::MD)
                    .fill(rgba(p.accent_soft))
                    .border(0.5, rgba(p.accent.with_alpha(96)))
                    .center()
                    .child(icon(&icons::DOWNLOAD, 18.0).color(rgba(p.accent))),
            )
            .child(
                col()
                    .gap(2.0)
                    .child(
                        text("Сохранённые офлайн")
                            .font(ty::UI_MEDIUM)
                            .color(rgba(p.text_1))
                            .single_line()
                            .truncate_fade(),
                    )
                    .child(
                        text(format!("{} треков", s.offline_tracks.len()))
                            .font(ty::MONO_MICRO)
                            .color(rgba(p.text_3)),
                    ),
            ),
    );
    if !s.playlists.is_empty() {
        for (i, pl) in s.playlists.iter().take(3).enumerate() {
            let pl_clone = pl.clone();
            pl_grid = pl_grid.child(
                col()
                    .key(format!("lib-pl-{i}"))
                    .role("button")
                    .label(pl.title.clone())
                    .focusable(true)
                    .grow(1.0)
                    .min_w(0.0)
                    .padding(14.0)
                    .gap(10.0)
                    .radius(radius::LG)
                    .fill(rgba(p.bg_elevated))
                    .border(0.5, rgba(p.line_subtle))
                    .hover(rgba(p.bg_hover))
                    .on_press(move |s: &mut State| s.open_playlist(&pl_clone))
                    .child(track_art(
                        pl.color_hex,
                        44.0,
                        radius::MD,
                        s.artwork_for(pl.artwork_url.as_deref()),
                    ))
                    .child(
                        col()
                            .gap(2.0)
                            .child(
                                text(pl.title.clone())
                                    .font(ty::UI_MEDIUM)
                                    .color(rgba(p.text_1))
                                    .single_line()
                                    .truncate_fade(),
                            )
                            .child(
                                text(format!("{} треков", pl.track_count))
                                    .font(ty::MONO_MICRO)
                                    .color(rgba(p.text_3)),
                            ),
                    ),
            );
        }
    } else if live {
        pl_grid = pl_grid.child(
            el().key("lib-pl-empty")
                .w_full()
                .padding(20.0)
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .child(
                    text(if s.auth_user.is_some() {
                        "У вас пока нет плейлистов в SoundCloud."
                    } else {
                        "Войдите в аккаунт SoundCloud, чтобы загрузить свои плейлисты."
                    })
                    .font(ty::BODY)
                    .color(rgba(p.text_2)),
                ),
        );
    } else {
        for (i, pl) in DEMO_PLAYLISTS.iter().enumerate() {
            pl_grid = pl_grid.child(
                col()
                    .key(format!("lib-pl-{i}"))
                    .grow(1.0)
                    .padding(14.0)
                    .gap(10.0)
                    .radius(radius::LG)
                    .fill(rgba(p.bg_elevated))
                    .border(0.5, rgba(p.line_subtle))
                    .child(track_art(pl.color_hex, 44.0, radius::MD, None))
                    .child(
                        col()
                            .gap(2.0)
                            .child(text(pl.name).font(ty::UI_MEDIUM).color(rgba(p.text_1)))
                            .child(
                                text(format!("{} треков", pl.count))
                                    .font(ty::MONO_MICRO)
                                    .color(rgba(p.text_3)),
                            ),
                    ),
            );
        }
    }

    col()
        .w_full()
        .gap(24.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(4.0)
                        .child(
                            text("Библиотека")
                                .font(ty::STAGE_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            text(format!(
                                "{liked_count} понравившихся  ·  {pl_count} плейлистов"
                            ))
                            .font(ty::MONO_DATA)
                            .color(rgba(p.text_2)),
                        ),
                )
                .child(circle_play_btn(
                    p,
                    "lib-play-all",
                    s.playing
                        && s.tracks
                            .iter()
                            .any(|t| t.id == s.current_track().id && t.liked),
                    true,
                    44.0,
                    |s| {
                        let list = match s.likes_tab {
                            LikesTab::History => &s.history_tracks,
                            LikesTab::Offline => &s.offline_tracks,
                            LikesTab::Local => &s.local_liked_tracks,
                            LikesTab::SoundCloud => &s.liked_tracks,
                        };
                        if !list.is_empty() {
                            if list.iter().any(|t| t.id == s.current_track().id) {
                                s.toggle_playing();
                            } else {
                                s.play_list(list.clone(), 0, false);
                            }
                        } else if s.likes_tab == LikesTab::SoundCloud
                            && let Some(first) = s.tracks.iter().position(|t| t.liked)
                        {
                            if s.current_track().id == s.tracks[first].id {
                                s.toggle_playing();
                            } else {
                                s.play_track(first, false);
                            }
                        }
                    },
                )),
        )
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text("Плейлисты")
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            row()
                                .key("lib-create-pl")
                                .role("button")
                                .label("Создать плейлист")
                                .focusable(true)
                                .h(30.0)
                                .px(10.0)
                                .gap(6.0)
                                .center_y()
                                .radius(radius::MD)
                                .fill(rgba(p.bg_elevated))
                                .border(0.5, rgba(p.line_strong))
                                .hover(rgba(p.bg_hover))
                                .on_press(|s: &mut State| s.open_create_playlist())
                                .child(icon(&icons::PLUS, 13.0).color(rgba(p.accent)).a11y_hidden())
                                .child(
                                    text("Создать")
                                        .font(ty::CAPTION_MEDIUM)
                                        .color(rgba(p.text_1))
                                        .a11y_hidden(),
                                ),
                        ),
                )
                .child(pl_grid),
        )
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text(if is_history_tab {
                                "История прослушивания"
                            } else if is_offline_tab {
                                "Сохранённые офлайн"
                            } else {
                                "Понравившиеся треки"
                            })
                            .font(ty::SECTION_TITLE)
                            .color(rgba(p.text_1)),
                        )
                        .child({
                            let mut controls = row().gap(8.0).center_y();
                            if is_history_tab && !s.history_tracks.is_empty() {
                                controls = controls.child(pill_btn(
                                    p,
                                    "lib-history-clear",
                                    "Очистить",
                                    false,
                                    30.0,
                                    |s| s.clear_history(),
                                ));
                            }
                            let tab_idx = match s.likes_tab {
                                LikesTab::SoundCloud => 0,
                                LikesTab::Local => 1,
                                LikesTab::Offline => 2,
                                LikesTab::History => 3,
                            };
                            controls.child(segmented(
                                p,
                                "lib-likes-tab",
                                &["SoundCloud", "Локальные", "Офлайн", "История"],
                                tab_idx,
                                88.0,
                                |s, i| {
                                    s.likes_tab = match i {
                                        1 => LikesTab::Local,
                                        2 => LikesTab::Offline,
                                        3 => LikesTab::History,
                                        _ => LikesTab::SoundCloud,
                                    };
                                },
                            ))
                        }),
                )
                .child(rows),
        )
}

static HERO_BG_SPEC: std::sync::OnceLock<rune::ShaderSpec> = std::sync::OnceLock::new();

// Pure-color ambient shader (NO photo texture, NO hard circles, 1-LSB dither against banding).
const HERO_AMBIENT_WGSL: &str = r#"
fn hash21(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let asp = max(u_rune.size.x / max(u_rune.size.y, 1.0), 0.5);
    let c0 = clamp(u_rune.params[0].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let c1 = clamp(u_rune.params[1].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let c2 = clamp(u_rune.params[2].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let c3 = clamp(u_rune.params[3].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let mode = u_rune.params[0].w;
    let fullscreen = u_rune.params[3].w;
    let t = u_rune.params[1].w * 0.28;
    let base = vec3<f32>(0.056, 0.056, 0.060);
    var col = base;

    // 0: Полотно (Aurora silk ribbons strictly from real cover palette).
    let qx = sin(uv.y * 3.1 + t * 0.48) * 0.16;
    let w = 0.5 + 0.5 * sin((uv.x * 3.2 + uv.y * 1.8 + qx * 3.0) * 1.35 + t * 0.58);
    let band = sin(uv.y * 3.14159);
    let k = (0.14 + 0.26 * w) * (0.48 + 0.52 * band);
    let m = mix(mix(c0, c1, w), mix(c2, c3, 1.0 - w), 0.35);
    col = mix(base, m, k);

    let edge = length((uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(1.08, 1.15));
    let vig = 1.0 - smoothstep(0.42, 1.16, edge) * select(0.24, 0.44, fullscreen > 0.5);
    col *= vig;
    col = clamp(col + vec3<f32>((hash21(in.pos.xy) - 0.5) / 255.0), vec3<f32>(0.0), vec3<f32>(1.0));
    return rune_from_srgb(vec4<f32>(col, 1.0));
}
"#;

fn rgb_floats(hex_rgb: u32) -> [f32; 3] {
    [
        ((hex_rgb >> 16) & 0xFF) as f32 / 255.0,
        ((hex_rgb >> 8) & 0xFF) as f32 / 255.0,
        (hex_rgb & 0xFF) as f32 / 255.0,
    ]
}

fn scale_rgb(rgb: u32, factor: f32) -> u32 {
    let r = ((((rgb >> 16) & 0xFF) as f32) * factor).clamp(0.0, 255.0) as u32;
    let g = ((((rgb >> 8) & 0xFF) as f32) * factor).clamp(0.0, 255.0) as u32;
    let b = (((rgb & 0xFF) as f32) * factor).clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

fn feed_palette_for(s: &State, artwork_url: Option<&str>, art_hex: u32) -> [u32; 4] {
    if let Some(url) = artwork_url
        && let Some(pal) = s.feed_card_palettes.get(url)
    {
        return *pal;
    }
    [
        art_hex,
        scale_rgb(art_hex, 0.78),
        scale_rgb(art_hex, 0.56),
        scale_rgb(art_hex, 1.12),
    ]
}

fn bg_layers_for_palette(s: &State, pal: [u32; 4], fullscreen: bool) -> Vec<El> {
    if s.auto_eco || s.hero_bg_effect == HeroBgEffect::Static {
        // Minimal mode still carries a subtle static tint matched to the actual cover.
        return vec![
            el().w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .fill(hex_alpha(pal[0], if fullscreen { 20 } else { 24 }))
                .a11y_hidden(),
        ];
    }
    let mode = 0.0;
    let spec = HERO_BG_SPEC.get_or_init(|| rune::ShaderSpec::new(HERO_AMBIENT_WGSL));
    let [r0, g0, b0] = rgb_floats(pal[0]);
    let [r1, g1, b1] = rgb_floats(pal[1]);
    let [r2, g2, b2] = rgb_floats(pal[2]);
    let [r3, g3, b3] = rgb_floats(pal[3]);
    let sh = rune::ElementShader::new(spec)
        .uniform_vec4([r0, g0, b0, mode])
        .uniform_vec4([r1, g1, b1, s.hero_bg_phase_secs])
        .uniform_vec4([r2, g2, b2, 0.0])
        .uniform_vec4([r3, g3, b3, if fullscreen { 1.0 } else { 0.0 }])
        .clock(false);
    vec![
        el().w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .fill(hex_alpha(pal[0], 24))
            .shader(sh)
            .a11y_hidden(),
    ]
}

/// Renders one of the 4 approved cover-tinted backgrounds (zero photo projection, zero hard circles).
pub(crate) fn hero_bg_layers(
    s: &State,
    _p: Palette,
    art_hex: u32,
    _pulse: f32,
    fullscreen: bool,
) -> Vec<El> {
    let tr = s.current_track();
    let has_real_cover = s.dominant_accent_url.is_some()
        && s.dominant_accent_url.as_deref() == tr.artwork_url.as_deref();
    let pal: [u32; 4] = if has_real_cover {
        s.cover_palette
    } else {
        [
            art_hex,
            scale_rgb(art_hex, 0.78),
            scale_rgb(art_hex, 0.56),
            scale_rgb(art_hex, 1.12),
        ]
    };
    bg_layers_for_palette(s, pal, fullscreen)
}

fn track_content(s: &State, p: Palette) -> El {
    let tr = s.current_track();
    let cur_id = tr.id;
    let liked = tr.liked;
    let disliked = s.is_disliked(cur_id);

    // Subtle YouTube-style ambient glow tinted from real cover art & synced to live bass energy.
    let pulse = if s.playing && !s.auto_eco {
        (0.76 + s.bass_energy * 0.42).clamp(0.72, 1.18)
    } else {
        0.78
    };
    let glow_stage = if !s.auto_eco {
        el().size(188.0, 188.0)
            .radius(radius::CANVAS)
            .shadow(0.0, 16.0, rgba(p.shadow_dock.with_alpha(120)))
            .child(track_art(
                tr.art_hex,
                188.0,
                radius::CANVAS,
                s.artwork_for(tr.artwork_url.as_deref()),
            ))
    } else {
        track_art(
            tr.art_hex,
            188.0,
            radius::CANVAS,
            s.artwork_for(tr.artwork_url.as_deref()),
        )
    };

    let right_lyrics = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(20.0)
        .center_y()
        .child(
            el().key("stage-lyrics-divider")
                .w(1.0)
                .h(184.0)
                .motion(motion::SNAPPY)
                .fill(rgba(p.line_subtle))
                .a11y_hidden(),
        )
        .child(mini_karaoke_panel(s, p));

    // D3 full-width hero card with selectable ambient background layers clipped inside rounded bounds.
    let mut stage = row()
        .w_full()
        .min_w(0.0)
        .padding(24.0)
        .gap(16.0)
        .center_y()
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_elevated))
        .border(
            0.5,
            if !s.auto_eco {
                hex_alpha(tr.art_hex, 62)
            } else {
                rgba(p.line_subtle)
            },
        )
        .clip_rounded(radius::CANVAS);
    for layer in hero_bg_layers(s, p, tr.art_hex, pulse, false) {
        stage = stage.child(layer);
    }
    let meta_col = col()
        .min_w(0.0)
        .pl(6.0)
        .gap(10.0)
        .w(if s.playing { 340.0 } else { 356.0 })
        .motion(motion::SNAPPY);
    let stage = stage
        .child(glow_stage)
        .child(
            meta_col
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().px(7.0)
                                .py(3.0)
                                .radius(radius::SM)
                                .fill(rgba(p.accent_soft))
                                .child(
                                    text(tr.genre.label()).font(ty::MICRO).color(rgba(p.accent)),
                                ),
                        )
                        .child(
                            text(format!("{} просл.  ·  {} лайков", tr.plays, tr.likes))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_3))
                                .single_line()
                                .truncate_fade(),
                        ),
                )
                .child({
                    let title_offset = if tr.title.chars().count() > 26 {
                        compute_marquee_offset(&tr.title, s.clock_secs, !s.auto_eco) * 1.4
                    } else {
                        0.0
                    };
                    el().w_full().h(36.0).clip_y().child(
                        el().w_full()
                            .h(36.0)
                            .clip_fade_x_edges(if title_offset > 1.0 { 12.0 } else { 0.0 }, 16.0)
                            .child(
                                text(tr.title.clone())
                                    .font(ty::STAGE_TITLE)
                                    .color(rgba(p.text_1))
                                    .single_line()
                                    .absolute(-title_offset, 0.0),
                            ),
                    )
                })
                .child(if let Some(aid) = tr.artist_id {
                    let aname = tr.artist.clone();
                    el().role("button")
                        .label(format!("Открыть артиста {aname}"))
                        .focusable(true)
                        .on_press(move |s: &mut State| s.open_artist(aid, &aname))
                        .child(
                            text(tr.artist.clone())
                                .font(ty::BODY_MEDIUM)
                                .color(rgba(p.text_2))
                                .single_line()
                                .truncate_fade(),
                        )
                } else {
                    text(tr.artist.clone())
                        .font(ty::BODY_MEDIUM)
                        .color(rgba(p.text_2))
                        .single_line()
                        .truncate_fade()
                })
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .pt(6.0)
                        .pb(2.0)
                        .child(hero_play_pill(
                            p,
                            "stage-play",
                            if s.playing {
                                "Пауза"
                            } else {
                                "Слушать"
                            },
                            s.playing,
                            |s| s.toggle_playing(),
                        ))
                        .child(icon_btn(
                            IconBtn {
                                key: "stage-like".into(),
                                label: "Нравится",
                                glyph: if liked {
                                    &icons::HEART_FILL
                                } else {
                                    &icons::HEART_LINE
                                },
                                size: 15.0,
                                box_size: 32.0,
                                fg: rgba(if liked { p.accent } else { p.text_2 }),
                                hover_bg: rgba(p.text_1.with_alpha(20)),
                            },
                            move |s| s.toggle_like_id(cur_id),
                        ))
                        .child(icon_btn(
                            IconBtn {
                                key: "stage-dislike".into(),
                                label: "Не нравится",
                                glyph: &icons::THUMBS_DOWN,
                                size: 15.0,
                                box_size: 32.0,
                                fg: if disliked {
                                    hex(0xEF4444)
                                } else {
                                    rgba(p.text_2)
                                },
                                hover_bg: rgba(p.text_1.with_alpha(20)),
                            },
                            move |s| s.toggle_dislike(cur_id),
                        ))
                        .child(icon_btn(
                            IconBtn {
                                key: "stage-add-pl".into(),
                                label: "Добавить в плейлист",
                                glyph: &icons::PLAYLIST_ADD,
                                size: 15.0,
                                box_size: 32.0,
                                fg: rgba(p.text_2),
                                hover_bg: rgba(p.text_1.with_alpha(20)),
                            },
                            |s| {
                                let cur = s.current_track().clone();
                                s.open_add_to_playlist(cur);
                            },
                        ))
                        .child(icon_btn(
                            IconBtn {
                                key: "stage-dl".into(),
                                label: if tr.offline {
                                    "Удалить из офлайна"
                                } else {
                                    "Сохранить офлайн"
                                },
                                glyph: if tr.offline {
                                    &icons::TRASH
                                } else {
                                    &icons::DOWNLOAD
                                },
                                size: 15.0,
                                box_size: 32.0,
                                fg: if tr.offline {
                                    hex(0xEF4444)
                                } else {
                                    rgba(p.text_2)
                                },
                                hover_bg: if tr.offline {
                                    hex_alpha(0xEF4444, 34)
                                } else {
                                    rgba(p.text_1.with_alpha(20))
                                },
                            },
                            |s| s.toggle_offline_current(),
                        ))
                        .child(icon_btn(
                            IconBtn {
                                key: "stage-mix".into(),
                                label: "Создать микс по треку",
                                glyph: &icons::RADIO,
                                size: 15.0,
                                box_size: 32.0,
                                fg: rgba(if s.wave_active { p.accent } else { p.text_2 }),
                                hover_bg: rgba(p.text_1.with_alpha(20)),
                            },
                            move |s| s.start_mix_from_track(cur_id),
                        ))
                        .child(icon_btn(
                            IconBtn {
                                key: "stage-share".into(),
                                label: "Скопировать ссылку с таймкодом",
                                glyph: &icons::SHARE,
                                size: 15.0,
                                box_size: 32.0,
                                fg: rgba(p.text_2),
                                hover_bg: rgba(p.text_1.with_alpha(20)),
                            },
                            |s| s.share_current_track(),
                        )),
                ),
        )
        .child(right_lyrics);

    const STAGE_BARS: usize = 156;
    let wave_header = row()
        .w_full()
        .justify_between()
        .center_y()
        .child(
            text(format_duration(
                (tr.duration_sec as f32 * s.progress) as u32,
            ))
            .font(ty::MONO_DATA)
            .color(rgba(p.accent)),
        )
        .child(
            el().key("stage-wave-mode")
                .role("button")
                .label("Сменить стиль волны")
                .focusable(true)
                .px(8.0)
                .py(3.0)
                .radius(radius::SM)
                .fill(rgba(p.bg_canvas))
                .border(0.5, rgba(p.line_subtle))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.set_waveform(s.waveform.next());
                    tx.blur();
                })
                .child(
                    text(s.waveform.label())
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_2)),
                ),
        )
        .child(
            text(format_duration(tr.duration_sec))
                .font(ty::MONO_DATA)
                .color(rgba(p.text_3)),
        );

    // Classic two-line callout below the waveform: container opens once for a cluster of comments,
    // stays steady while comments crossfade or are <= 3s apart, and collapses smoothly on real quiet gaps.
    let op_raw = if s.active_comment_idx.is_some() {
        s.comment_opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let lane_h = if s.comment_lane_open { 58.0 } else { 0.0 };
    // Single app-consistent SETTLE spring on lane height only; no nested competing springs.
    let mut callout_lane = el()
        .key("live-cmt-lane")
        .w_full()
        .h(lane_h)
        .clip_rounded(0.0)
        .motion(motion::SETTLE);

    if let Some(idx) = s.active_comment_idx
        && let Some(c) = s.comments.get(idx)
        && op_raw > 0.01
    {
        let op_u8 = |base: u8| ((base as f32) * op_raw).round().clamp(0.0, 255.0) as u8;
        let bars_f = STAGE_BARS as f32;
        let bar_idx = comment_bar_idx(c.timestamp_sec, tr.duration_sec, STAGE_BARS);
        let pin_x = (bar_idx as f32 + 0.5) / bars_f;
        const REF_W: f32 = 1080.0;
        let half_pill = 154.0 / REF_W;
        let pill_pos = ((pin_x - half_pill) / (1.0 - 2.0 * half_pill)).clamp(0.0, 1.0);

        let av = if let Some(img) = s.artwork_for(c.avatar_url.as_deref()) {
            el().size(24.0, 24.0)
                .radius(12.0)
                .clip_rounded(12.0)
                .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
        } else {
            el().size(24.0, 24.0)
                .radius(12.0)
                .fill(hex_alpha(c.color_hex, op_u8(56)))
                .border(0.75, hex_alpha(c.color_hex, op_u8(130)))
                .center()
                .child(
                    icon(&icons::USER, 12.0)
                        .color(hex_alpha(c.color_hex, op_u8(235)))
                        .a11y_hidden(),
                )
        };
        // Key by comment index so a newly arriving comment never inherits the previous one's ghost node.
        let pill = row()
            .key(format!("live-cmt-pill-{idx}"))
            .w(308.0)
            .px(10.0)
            .py(7.0)
            .gap(8.0)
            .center_y()
            .radius(radius::LG)
            .fill(rgba(p.bg_dock.with_alpha(op_u8(255))))
            .border(0.75, rgba(p.accent.with_alpha(op_u8(120))))
            .shadow(
                4.0,
                14.0,
                rgba(p.shadow_panel.with_alpha(op_u8(p.shadow_panel.a))),
            )
            .scale(0.97 + 0.03 * op_raw)
            .scale_motion(Anim::INSTANT)
            .child(av)
            .child(
                col()
                    .w(252.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        row()
                            .w_full()
                            .min_w(0.0)
                            .gap(6.0)
                            .center_y()
                            .child(
                                text(c.author.clone())
                                    .font(ty::MICRO)
                                    .color(rgba(p.accent.with_alpha(op_u8(255))))
                                    .single_line()
                                    .truncate_fade()
                                    .shrink(),
                            )
                            .child(
                                text(format_duration(c.timestamp_sec))
                                    .font(ty::MONO_MICRO)
                                    .color(rgba(p.text_3.with_alpha(op_u8(255))))
                                    .single_line(),
                            ),
                    )
                    .child({
                        // Collapse newlines/tabs to one line, clip Y too (`clip_fade_x_edges` is X-only),
                        // and give the scrolling text unconstrained width so it never wraps.
                        let single_body = c.body.split_whitespace().collect::<Vec<_>>().join(" ");
                        let min_text_w = (single_body.chars().count() as f32 * 8.0).max(252.0);
                        el().w(252.0).h(16.0).clip_y().child(
                            el().w(252.0)
                                .h(16.0)
                                .clip_fade_x_edges(
                                    if s.comment_scroll_offset > 1.0 {
                                        10.0
                                    } else {
                                        0.0
                                    },
                                    10.0,
                                )
                                .child(
                                    text(single_body)
                                        .font(ty::CAPTION)
                                        .color(rgba(p.text_1.with_alpha(op_u8(255))))
                                        .single_line()
                                        .w(min_text_w)
                                        .absolute(-s.comment_scroll_offset, 0.0),
                                ),
                        )
                    }),
            );
        // Mirror the exact 156-slot flex grid used by `waveform_scrubber` so the 1px stem
        // hits the dot's exact pixel center at every window width and DPI.
        let mut stem = row()
            .key(format!("live-cmt-stem-{idx}"))
            .w_full()
            .h(10.0)
            .absolute(0.0, 2.0)
            .a11y_hidden();
        for i in 0..STAGE_BARS {
            let slot = el().grow(1.0).min_w(0.0).h(10.0).center();
            stem = stem.child(if i == bar_idx {
                slot.child(
                    el().w(1.0)
                        .h(10.0)
                        .fill(rgba(p.accent.with_alpha(op_u8(165)))),
                )
            } else {
                slot
            });
        }
        callout_lane = callout_lane.child(stem).child(
            row()
                .key(format!("live-cmt-row-{idx}"))
                .w_full()
                .absolute(0.0, 12.0 + s.comment_slide_y)
                .child(el().grow(pill_pos.max(0.0001)))
                .child(pill)
                .child(el().grow((1.0 - pill_pos).max(0.0001))),
        );
    }

    let wave_card = col()
        .key("stage-wave-block")
        .w_full()
        .padding(20.0)
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_elevated))
        .border(0.5, rgba(p.line_subtle))
        .child(col().w_full().gap(12.0).child(wave_header).child({
            let stage_bars = active_wave_bars(s, tr.id as u32, STAGE_BARS);
            waveform_scrubber(
                p,
                WaveSpec {
                    key: "stage-wave",
                    bars_count: STAGE_BARS,
                    bar_w: 3.0,
                    fixed_gap: None,
                    seed: tr.id as u32,
                    custom_bars: stage_bars.as_deref(),
                    height: 84.0,
                    progress: s.progress,
                    style: s.waveform,
                    comments: &s.comments,
                    duration_sec: tr.duration_sec,
                    interactive: true,
                },
            )
        }))
        .child(callout_lane);

    let mut comments = col().w_full().gap(10.0);
    if s.comments.is_empty() {
        comments = comments.child(
            el().key("cmt-empty")
                .w_full()
                .padding(16.0)
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .child(
                    text("Комментариев к этому треку пока нет")
                        .font(ty::BODY)
                        .color(rgba(p.text_3)),
                ),
        );
    }
    for (i, c) in s.comments.iter().enumerate() {
        if c.timestamp_sec >= tr.duration_sec {
            continue;
        }
        let ratio = c.timestamp_sec as f32 / tr.duration_sec.max(1) as f32;
        let avatar = if let Some(img) = s.artwork_for(c.avatar_url.as_deref()) {
            el().key(format!("cmt-av-{i}"))
                .size(28.0, 28.0)
                .radius(14.0)
                .border(0.5, Color::WHITE.alpha(0.16))
                .clip_rounded(14.0)
                .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
        } else {
            el().key(format!("cmt-av-{i}"))
                .size(28.0, 28.0)
                .radius(14.0)
                .fill(rgba(p.bg_canvas))
                .border(0.5, rgba(p.line_strong))
                .center()
                .child(
                    text(c.initial.clone())
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_2)),
                )
        };
        comments = comments.child(
            row()
                .key(format!("cmt-{i}"))
                .w_full()
                .min_w(0.0)
                .padding(14.0)
                .gap(12.0)
                .center_y()
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .clip_rounded(radius::LG)
                .hover(rgba(p.bg_hover))
                .on_press(move |s: &mut State| s.seek_to(ratio))
                .child(avatar)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            row()
                                .w_full()
                                .min_w(0.0)
                                .gap(8.0)
                                .center_y()
                                .child(
                                    text(c.author.clone())
                                        .font(ty::UI_MEDIUM)
                                        .color(rgba(p.text_1))
                                        .single_line()
                                        .truncate_fade(),
                                )
                                .child(
                                    text(format_duration(c.timestamp_sec))
                                        .font(ty::MONO_MICRO)
                                        .color(rgba(p.accent)),
                                ),
                        )
                        .child(
                            text(c.body.clone())
                                .font(ty::BODY)
                                .color(rgba(p.text_2))
                                .w_full()
                                .min_w(0.0)
                                .wrap(),
                        ),
                ),
        );
    }

    col()
        .w_full()
        .gap(26.0)
        .child(stage)
        .child(wave_card)
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            icon(&icons::COMMENT, 15.0)
                                .color(rgba(p.text_2))
                                .a11y_hidden(),
                        )
                        .child(
                            text("Комментарии по таймкодам")
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1)),
                        ),
                )
                .child(comments),
        )
}

/// Categorized Settings shell with left inner sidebar and centered `640px` column.
fn settings_shell(s: &State, p: Palette) -> El {
    let cat = |key: &'static str, glyph: &'static Icon, sec: SettingsSection| {
        let active = s.settings_section == sec;
        row()
            .key(key)
            .role("button")
            .label(sec.title())
            .checked(active)
            .focusable(true)
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(radius::MD)
            .fill(rgba(if active {
                p.bg_active
            } else {
                p.bg_canvas.with_alpha(0)
            }))
            .border(
                0.5,
                rgba(if active {
                    p.line_strong
                } else {
                    p.line_subtle.with_alpha(0)
                }),
            )
            .hover(rgba(p.bg_hover))
            .motion(motion::SNAPPY)
            .on_press(move |s: &mut State| {
                s.settings_section = sec;
                s.audio_dropdown_open = false;
                if sec == SettingsSection::Storage {
                    s.send_cmd(BackendCmd::LoadStorageStats);
                }
            })
            .child(
                icon(glyph, 15.0)
                    .color(rgba(if active { p.accent } else { p.text_2 }))
                    .a11y_hidden(),
            )
            .child(
                text(sec.title())
                    .font(if active { ty::UI_MEDIUM } else { ty::UI })
                    .color(rgba(if active { p.text_1 } else { p.text_2 }))
                    .a11y_hidden(),
            )
    };

    let nav = col()
        .key("settings-nav")
        .w(248.0)
        .h_full()
        .px(12.0)
        .pt(22.0)
        .pb(110.0)
        .gap(3.0)
        .child(
            text("Настройки")
                .font(ty::SECTION_TITLE)
                .color(rgba(p.text_1))
                .pl(10.0)
                .pb(10.0),
        )
        .child(
            text("Персонализация")
                .font(ty::MICRO)
                .color(rgba(p.text_3))
                .pl(10.0)
                .pb(2.0),
        )
        .child(cat(
            "set-cat-appearance",
            &icons::PALETTE,
            SettingsSection::Appearance,
        ))
        .child(cat(
            "set-cat-visualizer",
            &icons::FEED,
            SettingsSection::Visualizer,
        ))
        .child(cat(
            "set-cat-lyrics",
            &icons::LYRICS,
            SettingsSection::Lyrics,
        ))
        .child(el().h(0.5).mx(10.0).my(8.0).fill(rgba(p.line_subtle)))
        .child(
            text("Звук и система")
                .font(ty::MICRO)
                .color(rgba(p.text_3))
                .pl(10.0)
                .pb(2.0),
        )
        .child(cat(
            "set-cat-playback",
            &icons::VOLUME,
            SettingsSection::Playback,
        ))
        .child(cat(
            "set-cat-perf",
            &icons::BOLT,
            SettingsSection::Performance,
        ))
        .child(cat(
            "set-cat-keys",
            &icons::KEYBOARD,
            SettingsSection::Shortcuts,
        ))
        .child(el().h(0.5).mx(10.0).my(8.0).fill(rgba(p.line_subtle)))
        .child(
            text("Аккаунт и хранилище")
                .font(ty::MICRO)
                .color(rgba(p.text_3))
                .pl(10.0)
                .pb(2.0),
        )
        .child(cat(
            "set-cat-account",
            &icons::USER,
            SettingsSection::Account,
        ))
        .child(cat(
            "set-cat-storage",
            &icons::DATABASE,
            SettingsSection::Storage,
        ))
        .child({
            #[cfg(any(debug_assertions, feature = "test-harness"))]
            {
                col()
                    .w_full()
                    .gap(2.0)
                    .child(el().h(0.5).mx(10.0).my(6.0).fill(rgba(p.line_subtle)))
                    .child(cat("set-cat-debug", &icons::BOLT, SettingsSection::Debug))
            }
            #[cfg(not(any(debug_assertions, feature = "test-harness")))]
            {
                el()
            }
        })
        .child(el().grow(1.0))
        .child(el().h(0.5).mx(10.0).my(6.0).fill(rgba(p.line_subtle)))
        .child(
            row()
                .key("set-check-updates")
                .role("button")
                .label("Проверить обновления")
                .focusable(true)
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(9.0)
                .center_y()
                .radius(radius::MD)
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State| {
                    if s.update_info.is_some() {
                        s.update_minimized = false;
                        s.update_modal_open = true;
                    } else {
                        s.check_updates();
                    }
                })
                .child(
                    icon(&icons::REFRESH, 14.0)
                        .color(rgba(if s.update_info.is_some() {
                            p.accent
                        } else {
                            p.text_3
                        }))
                        .a11y_hidden(),
                )
                .child(
                    text(
                        s.update_status_note
                            .clone()
                            .unwrap_or_else(|| "Обновления".to_owned()),
                    )
                    .font(ty::UI_MEDIUM)
                    .color(rgba(if s.update_info.is_some() {
                        p.accent
                    } else {
                        p.text_2
                    }))
                    .single_line()
                    .truncate_fade(),
                ),
        )
        .child(
            row()
                .key("set-support-cloudtips")
                .role("button")
                .label("Поддержать проект")
                .focusable(true)
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(9.0)
                .center_y()
                .radius(radius::MD)
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State| {
                    s.send_cmd(BackendCmd::OpenExternalUrl(
                        "https://pay.cloudtips.ru/p/0f9e310f".to_owned(),
                    ));
                })
                .child(
                    icon(&icons::BADGE, 14.0)
                        .color(hex(0xF59E0B))
                        .a11y_hidden(),
                )
                .child(
                    text("Поддержать")
                        .font(ty::UI_MEDIUM)
                        .color(rgba(p.text_2)),
                ),
        )
        .child(
            row()
                .key("set-report-bug")
                .role("button")
                .label("Нашёл баг")
                .focusable(true)
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(9.0)
                .center_y()
                .radius(radius::MD)
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State| {
                    let url = format!(
                        "https://github.com/rustcloud-app/RustCloud/issues/new?template=bug_report.yml&version={}",
                        env!("CARGO_PKG_VERSION")
                    );
                    s.send_cmd(BackendCmd::OpenExternalUrl(url));
                })
                .child(
                    icon(&icons::EXTERNAL, 14.0)
                        .color(rgba(p.text_3))
                        .a11y_hidden(),
                )
                .child(
                    text("Нашёл баг")
                        .font(ty::UI_MEDIUM)
                        .color(rgba(p.text_2)),
                ),
        );

    let section_body = settings_section_body(s, p);

    row()
        .w_full()
        .h_full()
        .child(nav)
        .child(el().w(0.5).h_full().fill(rgba(p.line_subtle)))
        .child(
            col()
                .key("viewport")
                .grow(1.0)
                .h_full()
                .scroll(ScrollSpec::default())
                .clip_fade(0.0, 0.0, 0.0, 96.0)
                .px(36.0)
                .pt(28.0)
                .pb(118.0)
                .child(
                    row()
                        .w_full()
                        .child(el().grow(1.0))
                        .child(
                            col()
                                .w(640.0)
                                .gap(22.0)
                                .child(
                                    col()
                                        .gap(4.0)
                                        .child(
                                            text(s.settings_section.title())
                                                .font(ty::STAGE_TITLE)
                                                .color(rgba(p.text_1)),
                                        )
                                        .child(
                                            text(s.settings_section.subtitle())
                                                .font(ty::BODY)
                                                .color(rgba(p.text_2)),
                                        ),
                                )
                                .child(section_body),
                        )
                        .child(el().grow(1.0)),
                ),
        )
}

fn settings_section_body(s: &State, p: Palette) -> El {
    let theme_idx = usize::from(!s.theme.is_dark());
    let wave_idx = match s.waveform {
        WaveformStyle::Pulse => 0,
        WaveformStyle::Fft => 1,
        WaveformStyle::Line => 2,
    };
    let codec_idx = match s.codec {
        StreamCodec::Opus => 0,
        StreamCodec::Mp3 => 1,
    };
    let density_idx = match s.density {
        rustcloud_core::Density::Compact => 0,
        rustcloud_core::Density::Default => 1,
        rustcloud_core::Density::Relaxed => 2,
    };

    match s.settings_section {
        SettingsSection::Lyrics => {
            fn model_badge(p: Palette, installed: bool, downloading: bool, pct: u32) -> El {
                let (label, fg, bg, border) = if downloading {
                    (
                        format!("Загрузка {pct}%"),
                        p.accent,
                        p.accent_soft,
                        p.accent.with_alpha(90),
                    )
                } else if installed {
                    (
                        "Готова".to_owned(),
                        p.status_ok,
                        p.status_ok.with_alpha(30),
                        p.status_ok.with_alpha(86),
                    )
                } else {
                    (
                        "Не скачана".to_owned(),
                        p.text_3,
                        p.bg_canvas,
                        p.line_subtle,
                    )
                };
                el().px(9.0)
                    .py(3.0)
                    .radius(radius::SM)
                    .fill(rgba(bg))
                    .border(0.5, rgba(border))
                    .child(text(label).font(ty::CAPTION_MEDIUM).color(rgba(fg)))
            }

            fn model_action(
                p: Palette,
                key: &'static str,
                installed: bool,
                downloading: bool,
                progress: f32,
                on_press: impl Fn(&mut State) + 'static,
            ) -> El {
                if downloading {
                    el().w(140.0)
                        .h(6.0)
                        .radius(3.0)
                        .fill(rgba(p.bg_active))
                        .child(
                            el().w((140.0 * progress.clamp(0.0, 1.0)).max(6.0))
                                .h(6.0)
                                .radius(3.0)
                                .fill(rgba(p.accent)),
                        )
                } else {
                    pill_btn(
                        p,
                        key,
                        if installed {
                            "Обновить"
                        } else {
                            "Установить"
                        },
                        !installed,
                        32.0,
                        on_press,
                    )
                }
            }

            let whisper_pct = (s.whisper_dl_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            let giga_pct = (s.gigaam_dl_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            let uvr_pct = (s.vocal_sep_progress.clamp(0.0, 1.0) * 100.0).round() as u32;

            let whisper_desc = s
                .whisper_status_note
                .clone()
                .filter(|_| !s.whisper_installed || s.whisper_downloading)
                .unwrap_or_else(|| {
                    "Подходит для любых языков. Base ~142 МБ, Small ~466 МБ, Turbo ~547 МБ."
                        .to_owned()
                });
            let giga_desc = s
                .gigaam_status_note
                .clone()
                .filter(|_| !s.gigaam_installed || s.gigaam_downloading)
                .unwrap_or_else(|| {
                    "Точнее распознаёт русский рэп и быструю речь (~344 МБ).".to_owned()
                });
            let uvr_desc = s
                .vocal_sep_note
                .clone()
                .filter(|_| !s.vocal_sep_installed || s.vocal_sep_downloading)
                .unwrap_or_else(|| {
                    "Отделяет голос от бита перед распознаванием (~66 МБ).".to_owned()
                });

            let mut default_rows = vec![settings_row(
                p,
                "Чем распознавать треки",
                if s.asr_engine_gigaam {
                    "Выбран GigaAM: лучше для русского языка."
                } else {
                    "Выбран Whisper: работает с русским, английским и другими языками."
                },
                segmented(
                    p,
                    "set-asr-engine",
                    &["Whisper", "GigaAM"],
                    usize::from(s.asr_engine_gigaam),
                    82.0,
                    |s, i| s.asr_engine_gigaam = i == 1,
                ),
            )];
            if !s.asr_engine_gigaam {
                default_rows.push(settings_row(
                    p,
                    "Язык распознавания",
                    "Auto определяет язык сам; RU или EN ускоряют и улучшают точность.",
                    segmented(
                        p,
                        "set-whisper-lang",
                        &["Auto", "RU", "EN"],
                        s.whisper_lang as usize,
                        56.0,
                        |s, i| s.whisper_lang = i.min(2) as u8,
                    ),
                ));
                default_rows.push(settings_row(
                    p,
                    "Размер модели Whisper",
                    "Base быстрее, Small и Turbo точнее на сложном звуке.",
                    segmented(
                        p,
                        "set-whisper-model",
                        &["Base", "Small", "Turbo"],
                        s.whisper_model.min(2) as usize,
                        68.0,
                        |s, i| s.whisper_model = i.min(2) as u8,
                    ),
                ));
            }

            col()
                .w_full()
                .gap(20.0)
                .child(settings_group(p, "Распознавание речи", default_rows))
                .child(settings_group(
                    p,
                    "Модели на компьютере",
                    vec![
                        settings_row(
                            p,
                            "GigaAM v3 (русский)",
                            &giga_desc,
                            row()
                                .gap(10.0)
                                .center_y()
                                .child(model_badge(
                                    p,
                                    s.gigaam_installed,
                                    s.gigaam_downloading,
                                    giga_pct,
                                ))
                                .child(model_action(
                                    p,
                                    "set-gigaam-dl",
                                    s.gigaam_installed,
                                    s.gigaam_downloading,
                                    s.gigaam_dl_progress,
                                    |s| s.send_cmd(BackendCmd::DownloadGigaAm),
                                )),
                        ),
                        settings_row(
                            p,
                            "whisper.cpp (все языки)",
                            &whisper_desc,
                            row()
                                .gap(10.0)
                                .center_y()
                                .child(model_badge(
                                    p,
                                    s.whisper_installed,
                                    s.whisper_downloading,
                                    whisper_pct,
                                ))
                                .child(model_action(
                                    p,
                                    "set-whisper-dl",
                                    s.whisper_installed,
                                    s.whisper_downloading,
                                    s.whisper_dl_progress,
                                    |s| {
                                        let model = match s.whisper_model {
                                            1 => crate::backend::WhisperModel::Small,
                                            2 => crate::backend::WhisperModel::Turbo,
                                            _ => crate::backend::WhisperModel::Base,
                                        };
                                        s.send_cmd(BackendCmd::DownloadWhisper(model));
                                    },
                                )),
                        ),
                        settings_row(
                            p,
                            "Отделение вокала (UVR)",
                            &uvr_desc,
                            row()
                                .gap(10.0)
                                .center_y()
                                .child(model_badge(
                                    p,
                                    s.vocal_sep_installed,
                                    s.vocal_sep_downloading,
                                    uvr_pct,
                                ))
                                .child(model_action(
                                    p,
                                    "set-vocal-sep-dl",
                                    s.vocal_sep_installed,
                                    s.vocal_sep_downloading,
                                    s.vocal_sep_progress,
                                    |s| s.send_cmd(BackendCmd::DownloadVocalSep),
                                )),
                        ),
                        settings_row(
                            p,
                            "Отделять вокал автоматически",
                            "Помогает, если бит и бас заглушают голос.",
                            tactile_switch(
                                p,
                                "set-vocal-sep",
                                "Отделять вокал",
                                s.use_vocal_sep,
                                |s| s.use_vocal_sep = !s.use_vocal_sep,
                            ),
                        ),
                    ],
                ))
                .child(settings_group(
                    p,
                    "Готовые тексты",
                    vec![
                        settings_row(
                            p,
                            "Общая база rustcloud-app/lyrics",
                            "Сначала проверяет проверенные тексты сообщества, затем lrclib.net.",
                            tactile_switch(
                                p,
                                "set-community-lrc",
                                "Искать в базе LRC",
                                s.community_lrc_sync,
                                |s| s.community_lrc_sync = !s.community_lrc_sync,
                            ),
                        ),
                        settings_row(
                            p,
                            "Кэш текстов",
                            "Удаляет сохранённые LRC и загружает текст текущего трека заново.",
                            pill_btn(
                                p,
                                "set-lyrics-clear",
                                "Очистить",
                                false,
                                32.0,
                                |s| {
                                    s.send_cmd(BackendCmd::ClearLyricsCache);
                                },
                            ),
                        ),
                    ],
                ))
        }
        SettingsSection::Appearance => col().w_full().gap(20.0).child(settings_group(
            p,
            "Тема",
            vec![
                settings_row(
                    p,
                    "Цветовая тема",
                    "Мгновенное переключение между тёмной и светлой палитрами.",
                    segmented(
                        p,
                        "set-theme",
                        &["Тёмная", "Светлая"],
                        theme_idx,
                        72.0,
                        |s, i| {
                            s.set_theme(if i == 0 {
                                BuiltinTheme::SoundCloudDark
                            } else {
                                BuiltinTheme::SoundCloudLight
                            });
                        },
                    ),
                ),
                settings_row(
                    p,
                    "Динамический акцент обложки",
                    "Лёгкая подсветка баннера и активного трека в цвет обложки.",
                    tactile_switch(
                        p,
                        "set-dyn",
                        "Динамический акцент обложки",
                        s.dynamic_accent,
                        |s| s.dynamic_accent = !s.dynamic_accent,
                    ),
                ),
                settings_row(
                    p,
                    "Фон «Сейчас играет» и караоке",
                    "Эффект атмосферной подсветки вокруг обложки и текста.",
                    {
                        let idx = HeroBgEffect::ALL
                            .iter()
                            .position(|&e| e == s.hero_bg_effect)
                            .unwrap_or(0);
                        segmented(
                            p,
                            "set-hero-bg",
                            &["Полотно", "Минимал"],
                            idx,
                            96.0,
                            |s, i| {
                                if let Some(&eff) = HeroBgEffect::ALL.get(i) {
                                    s.hero_bg_effect = eff;
                                }
                            },
                        )
                    },
                ),
                settings_row(
                    p,
                    "Плотность списка треков",
                    "Высота строк в Трендах, Ленте и Библиотеке.",
                    segmented(
                        p,
                        "set-density",
                        &["Компакт.", "Обычно", "Свободно"],
                        density_idx,
                        74.0,
                        |s, i| {
                            s.density = match i {
                                0 => rustcloud_core::Density::Compact,
                                2 => rustcloud_core::Density::Relaxed,
                                _ => rustcloud_core::Density::Default,
                            };
                        },
                    ),
                ),
            ],
        )),
        SettingsSection::Visualizer => settings_group(
            p,
            "Визуализатор шкалы",
            vec![
                settings_row(
                    p,
                    "Стиль визуализации",
                    "Режим живой волны внутри плавающего дока.",
                    segmented(
                        p,
                        "set-wave",
                        &["Пульс", "FFT", "Линия"],
                        wave_idx,
                        60.0,
                        |s, i| s.set_waveform(WaveformStyle::ALL[i.min(2)]),
                    ),
                ),
                settings_row(
                    p,
                    "Eco-режим в фоне",
                    "Отключает FFT, анимацию волны и размытие при простое или в трее.",
                    tactile_switch(
                        p,
                        "set-eco",
                        "Eco-режим в фоне",
                        s.eco_background,
                        |s| s.set_eco(!s.eco_background),
                    ),
                ),
            ],
        ),
        SettingsSection::Playback => {
            let mut eq_chips = row().w_full().gap(6.0).center_y();
            for (i, preset) in EqPreset::ALL.into_iter().enumerate() {
                let active = s.eq_preset == preset;
                eq_chips = eq_chips.child(
                    el().key(format!("eq-{i}"))
                        .role("button")
                        .label(preset.label())
                        .checked(active)
                        .focusable(true)
                        .h(30.0)
                        .px(12.0)
                        .radius(radius::MD)
                        .center()
                        .fill(rgba(if active { p.accent } else { p.bg_canvas }))
                        .border(0.5, rgba(if active { p.accent } else { p.line_subtle }))
                        .hover(rgba(if active { p.accent_hover } else { p.bg_hover }))
                        .on_press(move |s: &mut State| s.set_eq_preset(preset))
                        .child(
                            text(preset.label())
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(if active { p.accent_ink } else { p.text_2 }))
                                .a11y_hidden(),
                        ),
                );
            }
            let pb: El = col()
                .w_full()
                .gap(20.0)
                .child(settings_group(
                    p,
                    "Аудиодвижок",
                    vec![
                        settings_row(
                            p,
                            "Кодек потока",
                            "Opus 160 кбит/с экономит трафик при более чистом звуке.",
                            segmented(p, "set-codec", &["Opus", "MP3"], codec_idx, 60.0, |s, i| {
                                s.set_codec(StreamCodec::ALL[i.min(1)]);
                            }),
                        ),
                        settings_row(
                            p,
                            "Нормализация громкости",
                            "Выравнивает воспринимаемую громкость (RMS + soft-лимитер).",
                            tactile_switch(
                                p,
                                "set-norm",
                                "Нормализация громкости",
                                s.normalize_loudness,
                                |s| s.normalize_loudness = !s.normalize_loudness,
                            ),
                        ),
                        settings_row(
                            p,
                            "Глобальные медиа-клавиши",
                            "Управление воспроизведением кнопками клавиатуры.",
                            tactile_switch(
                                p,
                                "set-media",
                                "Глобальные медиа-клавиши",
                                s.media_keys,
                                |s| s.toggle_media_keys(),
                            ),
                        ),
                        audio_device_dropdown(s, p),
                    ],
                ))
                .child(settings_group(
                    p,
                    "Эквалайзер",
                    vec![
                        col()
                            .w_full()
                            .px(14.0)
                            .py(12.0)
                            .gap(14.0)
                            .child(
                                row()
                                    .w_full()
                                    .justify_between()
                                    .center_y()
                                    .child(
                                        col()
                                            .gap(2.0)
                                            .child(
                                                text("Настройка частот")
                                                    .font(ty::UI_MEDIUM)
                                                    .color(rgba(p.text_1)),
                                            )
                                            .child(
                                                text(
                                                    "10 полос от −12 до +12 дБ. При ручной правке включается «Свой».",
                                                )
                                                .font(ty::CAPTION)
                                                .color(rgba(p.text_3)),
                                            ),
                                    )
                                    .child(
                                        el().key("eq-reset")
                                            .role("button")
                                            .label("Сбросить эквалайзер")
                                            .focusable(true)
                                            .h(28.0)
                                            .px(12.0)
                                            .radius(radius::MD)
                                            .fill(rgba(p.bg_canvas))
                                            .border(0.5, rgba(p.line_strong))
                                            .hover(rgba(p.bg_hover))
                                            .center()
                                            .on_press(|s: &mut State| s.reset_eq())
                                            .child(
                                                text("Сбросить")
                                                    .font(ty::CAPTION_MEDIUM)
                                                    .color(rgba(p.text_2))
                                                    .a11y_hidden(),
                                            ),
                                    ),
                            )
                            .child(eq_chips)
                            .child(eq_fader_bay(s, p)),
                    ],
                ));
            // Keep wrapper depth constant so Audio/EQ cards never re-mount or jump when opening menu.
            let mut host = el().key("playback-host").w_full().child(pb);
            if s.audio_dropdown_open {
                host = host.child(
                    row()
                        .w_full()
                        .pr(20.0)
                        .justify_end()
                        .absolute(0.0, 244.0)
                        .child(audio_device_menu(s, p)),
                );
            }
            host
        }
        SettingsSection::Performance => settings_group(
            p,
            "Бюджет ресурсов",
            vec![
                settings_row(
                    p,
                    "Eco-режим в фоне",
                    "Останавливает бегущую строку, FFT и размытие фона.",
                    tactile_switch(
                        p,
                        "set-eco",
                        "Eco-режим в фоне",
                        s.eco_background,
                        |s| s.set_eco(!s.eco_background),
                    ),
                ),
                settings_row(
                    p,
                    "Состояние подключения",
                    &s.live_status.label(),
                    el().w(8.0).h(8.0).radius(4.0).fill(match s.live_status {
                        LiveStatus::Live => rgba(p.status_ok),
                        LiveStatus::Connecting => rgba(p.accent),
                        LiveStatus::OfflineDemo => rgba(p.text_3),
                        LiveStatus::Error(_) => hex(0xEF4444),
                    }),
                ),
            ],
        ),
        SettingsSection::Shortcuts => col()
            .w_full()
            .gap(18.0)
            .child(settings_group(
                p,
                "Воспроизведение",
                vec![
                    shortcut_row(p, "Воспроизведение / Пауза", &["Space"]),
                    shortcut_row(p, "Перемотка −5с / +5с", &["←", "→"]),
                    shortcut_row(p, "Предыдущий / следующий трек", &["Ctrl", "← / →"]),
                    shortcut_row(p, "Добавить в избранное", &["L"]),
                    shortcut_row(p, "Выключить / включить звук", &["M"]),
                ],
            ))
            .child(settings_group(
                p,
                "Навигация и мышь",
                vec![
                    shortcut_row(p, "Назад / Вперёд по экранам", &["Mouse 4", "Mouse 5"]),
                    shortcut_row(p, "Пролистать полки на главной", &["Drag"]),
                ],
            ))
            .child(settings_group(
                p,
                "Поиск и окна",
                vec![
                    shortcut_row(p, "Палитра команд и живой поиск", &["Ctrl", "K"]),
                    shortcut_row(p, "Закрыть окно или очередь", &["Esc"]),
                ],
            )),
        SettingsSection::Account => col()
            .w_full()
            .gap(20.0)
            .child(settings_group(
                p,
                "Аккаунт SoundCloud",
                if s.auth_user.is_some() {
                    vec![account_preview_row(s, p)]
                } else {
                    vec![account_preview_row(s, p), oauth_settings_row(s, p)]
                },
            ))
            .child(settings_group(
                p,
                "Поддержка проекта",
                vec![settings_row(
                    p,
                    "Бейдж донатера",
                    "Выдаётся при донате от 500 ₽. Укажите свой SoundCloud ID в комментарии.",
                    pill_btn(p, "set-account-cloudtips", "CloudTips", false, 32.0, |s| {
                        s.send_cmd(BackendCmd::OpenExternalUrl(
                            "https://pay.cloudtips.ru/p/0f9e310f".to_owned(),
                        ));
                    }),
                )],
            )),
        SettingsSection::Storage => storage_settings_panel(s, p),
        #[cfg(any(debug_assertions, feature = "test-harness"))]
        SettingsSection::Debug => debug_settings_panel(s, p),
    }
}

#[cfg(any(debug_assertions, feature = "test-harness"))]
fn debug_settings_panel(s: &State, p: Palette) -> El {
    col()
        .w_full()
        .gap(20.0)
        .child(settings_group(
            p,
            "Экраны и модалки",
            vec![
                settings_row(
                    p,
                    "Экран приветствия",
                    "Открыть онбординг заново.",
                    pill_btn(p, "dbg-open-onb", "Открыть", false, 30.0, |s| {
                        s.route = Route::Onboarding;
                    }),
                ),
                settings_row(
                    p,
                    "Окно входа",
                    "Показать auth_modal с ручным вводом токена.",
                    pill_btn(p, "dbg-open-auth", "Открыть", false, 30.0, |s| {
                        s.auth_modal_open = true;
                        s.auth_error = None;
                    }),
                ),
                settings_row(
                    p,
                    "Окно обновления",
                    "Показать превью update_modal с тестовым changelog.",
                    pill_btn(p, "dbg-open-update", "Открыть", false, 30.0, |s| {
                        s.update_info = Some(crate::backend::UpdateInfo {
                            version: "9.9.9-debug".to_owned(),
                            tag: "v9.9.9-debug".to_owned(),
                            body: "## Что нового\n- **Тестовая запись** для проверки Markdown\n- Кнопка `Позже` сворачивает окно".to_owned(),
                            zip_url: String::new(),
                            sha256_url: None,
                        });
                        s.update_minimized = false;
                        s.update_modal_open = true;
                    }),
                ),
            ],
        ))
        .child(settings_group(
            p,
            "Состояния и уведомления",
            vec![
                settings_row(
                    p,
                    "Тестовые тосты",
                    "Проверить стек in-app уведомлений (успех и ошибка).",
                    row()
                        .gap(6.0)
                        .child(pill_btn(p, "dbg-toast-ok", "OK", false, 30.0, |s| {
                            s.push_toast("Трек скачан в офлайн (тест)", false);
                        }))
                        .child(pill_btn(p, "dbg-toast-err", "Ошибка", false, 30.0, |s| {
                            s.push_toast("Не удалось загрузить поток (тест)", true);
                        })),
                ),
                settings_row(
                    p,
                    "Skeleton в Трендах",
                    "Включить или выключить загрузку в Трендах.",
                    tactile_switch(
                        p,
                        "dbg-trends-skel",
                        "Skeleton в Трендах",
                        s.trends_loading,
                        |s| {
                            s.trends_loading = !s.trends_loading;
                            if s.trends_loading {
                                s.navigate(Route::Trends);
                            }
                        },
                    ),
                ),
                settings_row(
                    p,
                    "Симуляция без rustcloud-auth.exe",
                    "При нажатии входа показывать ошибку отсутствия бинаря.",
                    tactile_switch(
                        p,
                        "dbg-no-auth-exe",
                        "Симуляция отсутствия rustcloud-auth.exe",
                        s.debug_simulate_no_auth_exe,
                        |s| s.debug_simulate_no_auth_exe = !s.debug_simulate_no_auth_exe,
                    ),
                ),
            ],
        ))
}

fn role_badge(tier: &str, p: Palette, size: f32) -> El {
    let (color, label) = match tier {
        "founder" => (rgba(p.accent), "Создатель"),
        "contributor" => (hex(0x38BDF8), "Контрибьютор"),
        _ => (hex(0xF59E0B), "Донатер"),
    };
    el().w(size)
        .h(size)
        .center()
        .shrink()
        .role("img")
        .label(label)
        .child(icon(&icons::BADGE, size).color(color).a11y_hidden())
}

pub(crate) fn eq_fader_bay(s: &State, p: Palette) -> El {
    const FREQ_LABELS: [&str; 10] = [
        "31", "62", "125", "250", "500", "1K", "2K", "4K", "8K", "16K",
    ];
    const GRID_TOP: f32 = 34.0;
    const GRID_H: f32 = 140.0;
    const GRID_MID: f32 = GRID_TOP + GRID_H * 0.5;

    let mut grid = el().w_full().h(214.0).absolute(0.0, 0.0).a11y_hidden();
    for (i, label) in ["+12", "+6", "0", "−6", "−12"].into_iter().enumerate() {
        let gy = GRID_TOP + (GRID_H / 4.0) * i as f32;
        let zero = i == 2;
        grid = grid
            .child(
                el().w_full()
                    .h(if zero { 1.0 } else { 0.5 })
                    .absolute(0.0, gy)
                    .pl(34.0)
                    .child(
                        el().w_full()
                            .h(if zero { 1.0 } else { 0.5 })
                            .fill(rgba(if zero { p.line_strong } else { p.line_subtle })),
                    ),
            )
            .child(
                text(label)
                    .font(ty::MONO_MICRO)
                    .color(rgba(if zero { p.text_2 } else { p.text_3 }))
                    .w(28.0)
                    .absolute(8.0, gy - 6.0),
            );
    }

    let mut cols = row().w_full().h(214.0).absolute(0.0, 0.0).pl(36.0).pr(10.0);
    for (band, freq) in FREQ_LABELS.into_iter().enumerate() {
        let g = s.eq_gains[band].clamp(-12.0, 12.0);
        let dragging = s.eq_drag_band == Some(band);
        let knob_y = GRID_MID - (g / 12.0) * (GRID_H * 0.5);
        let knob_sz = if dragging { 14.0 } else { 11.0 };
        let fill_top = knob_y.min(GRID_MID);
        let fill_h = (knob_y - GRID_MID).abs().max(2.0);
        let val_str = if g > 0.05 {
            format!("+{g:.1}")
        } else if g < -0.05 {
            format!("−{:.1}", g.abs())
        } else {
            "0.0".to_owned()
        };

        // Continuous drag slider with magnetic detents at 0, ±6, ±12 dB.
        let drag_zone = el()
            .key(format!("eq-band-{band}"))
            .role("slider")
            .label(format!("{freq} Гц: {val_str} дБ"))
            .w(32.0)
            .h(GRID_H)
            .on_drag(move |s: &mut State, d: &mut Drag, _tx: &mut Tx| {
                if d.phase == Phase::Up && d.cancelled() {
                    let orig = s.eq_drag_origin;
                    s.eq_drag_band = None;
                    s.set_eq_band(band, orig);
                    return;
                }
                if d.phase == Phase::Down {
                    s.eq_drag_origin = s.eq_gains[band];
                    s.eq_drag_band = Some(band);
                }
                let db = magnetic_eq_gain(d.y / d.h.max(1.0));
                s.set_eq_band(band, db);
                if d.phase == Phase::Up {
                    s.eq_drag_band = None;
                }
            });

        cols =
            cols.child(
                el().grow(1.0)
                    .h(214.0)
                    .child(row().w_full().absolute(0.0, 10.0).center().child(
                        text(val_str).font(ty::MONO_MICRO).color(rgba(
                            if dragging || g.abs() > 0.05 {
                                p.accent
                            } else {
                                p.text_3
                            },
                        )),
                    ))
                    .child(
                        el().w_full()
                            .h(GRID_H)
                            .absolute(0.0, GRID_TOP)
                            .center()
                            .child(el().w(4.0).h(GRID_H).radius(2.0).fill(rgba(p.bg_active))),
                    )
                    .child(
                        el().w_full()
                            .h(fill_h)
                            .absolute(0.0, fill_top)
                            .center()
                            .motion(motion::SNAPPY)
                            .child(el().w(4.0).h(fill_h).radius(2.0).fill(rgba(p.accent))),
                    )
                    .child(
                        el().w_full()
                            .h(knob_sz)
                            .absolute(0.0, knob_y - knob_sz * 0.5)
                            .center()
                            .motion(motion::SNAPPY)
                            .child(
                                el().size(knob_sz, knob_sz)
                                    .radius(knob_sz * 0.5)
                                    .fill(rgba(if dragging { p.accent } else { p.bg_elevated }))
                                    .border(2.0, rgba(p.accent)),
                            ),
                    )
                    .child(
                        el().w_full()
                            .h(GRID_H)
                            .absolute(0.0, GRID_TOP)
                            .center()
                            .child(drag_zone),
                    )
                    .child(
                        row()
                            .w_full()
                            .absolute(0.0, 188.0)
                            .center()
                            .child(text(freq).font(ty::MONO_MICRO).color(rgba(p.text_2))),
                    ),
            );
    }

    el().key("eq-fader-bay")
        .w_full()
        .h(214.0)
        .radius(10.0)
        .fill(rgba(p.bg_shell))
        .border(0.5, rgba(p.line_subtle))
        .child(grid)
        .child(cols)
}

fn shortcut_row(p: Palette, action: &'static str, keys: &[&'static str]) -> El {
    let mut caps = row().gap(5.0).center_y();
    for &k in keys {
        caps = caps.child(
            el().min_w(28.0)
                .h(24.0)
                .px(8.0)
                .center()
                .radius(radius::SM)
                .fill(rgba(p.bg_shell))
                .border(0.75, rgba(p.line_strong))
                .child(text(k).font(ty::MONO_MICRO).color(rgba(p.text_1))),
        );
    }
    row()
        .w_full()
        .h(48.0)
        .px(14.0)
        .justify_between()
        .center_y()
        .child(text(action).font(ty::UI_MEDIUM).color(rgba(p.text_1)))
        .child(caps)
}

fn account_preview_row(s: &State, p: Palette) -> El {
    let badge_text = if let Some(ref user) = s.auth_user {
        format!("@{user}")
    } else {
        "Гостевой режим".to_owned()
    };
    let desc = if s.auth_user.is_some() {
        "Подключено через Диспетчер учётных данных Windows."
    } else {
        "Синхронизация лайков, ленты и плейлистов через окно входа."
    };

    row()
        .w_full()
        .min_h(58.0)
        .px(14.0)
        .py(10.0)
        .gap(16.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("Аккаунт SoundCloud")
                                .font(ty::UI_MEDIUM)
                                .color(rgba(p.text_1)),
                        )
                        .child(
                            row()
                                .px(8.0)
                                .h(20.0)
                                .gap(5.0)
                                .center_y()
                                .radius(10.0)
                                .fill(rgba(p.status_ok.with_alpha(30)))
                                .border(0.5, rgba(p.status_ok.with_alpha(72)))
                                .child(el().size(6.0, 6.0).radius(3.0).fill(rgba(p.status_ok)))
                                .child(text(badge_text).font(ty::MICRO).color(rgba(p.status_ok))),
                        ),
                )
                .child(
                    text(desc)
                        .font(ty::CAPTION)
                        .color(rgba(p.text_3))
                        .single_line()
                        .truncate_fade(),
                ),
        )
        .child(
            el().key("open-signin-btn")
                .role("button")
                .label("Войти в SoundCloud")
                .focusable(true)
                .h(32.0)
                .px(13.0)
                .radius(radius::MD)
                .fill(rgba(p.accent))
                .hover(rgba(p.accent_hover))
                .center()
                .on_press(|s: &mut State| {
                    if s.auth_user.is_some() {
                        s.disconnect_oauth();
                    } else {
                        s.open_browser_signin();
                    }
                })
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            icon(&icons::GLOBE, 14.0)
                                .color(rgba(p.accent_ink))
                                .a11y_hidden(),
                        )
                        .child(
                            text(if s.auth_user.is_some() {
                                "Отключить"
                            } else {
                                "Войти"
                            })
                            .font(ty::CAPTION_MEDIUM)
                            .color(rgba(p.accent_ink))
                            .a11y_hidden(),
                        ),
                ),
        )
}

fn settings_group(p: Palette, title: &str, rows: Vec<El>) -> El {
    let mut card = col()
        .w_full()
        .padding(6.0)
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_elevated))
        .border(0.5, rgba(p.line_subtle));
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            card = card.child(el().h(0.5).mx(14.0).fill(rgba(p.line_subtle)));
        }
        card = card.child(r);
    }
    col()
        .w_full()
        .gap(8.0)
        .child(
            text(title)
                .font(ty::CAPTION_MEDIUM)
                .color(rgba(p.text_3))
                .ml(4.0),
        )
        .child(card)
}

fn settings_row(p: Palette, title: &str, desc: &str, control: El) -> El {
    row()
        .w_full()
        .min_h(48.0)
        .px(14.0)
        .py(8.0)
        .gap(16.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(title).font(ty::UI_MEDIUM).color(rgba(p.text_1)))
                .child(
                    text(desc)
                        .font(ty::CAPTION)
                        .color(rgba(p.text_3))
                        .w_full()
                        .wrap(),
                ),
        )
        .child(control)
}

/// Floating Player Dock anchored over the bottom of the inset canvas.
pub(crate) fn player_dock(s: &State, p: Palette) -> El {
    let tr = s.current_track();
    let cur_id = tr.id;
    let liked = tr.liked;
    let disliked = s.is_disliked(cur_id);

    let compact = s.queue_open;
    let mut dock = row()
        .key("player-dock")
        .w_full()
        .h(74.0)
        .px(if compact { 12.0 } else { 14.0 })
        .gap(8.0)
        .center_y()
        .radius(radius::DOCK)
        .fill(rgba(p.bg_dock))
        .border(0.5, rgba(p.line_strong))
        .shadow(10.0, 28.0, rgba(p.shadow_dock))
        .motion(motion::SETTLE)
        .on_press(|_: &mut State| {});

    if !s.eco_background {
        dock = dock.backdrop_blur(18.0);
    }

    let title_box_w = if compact { 96.0 } else { 144.0 };
    // Auto-sized to fit art (44) + title + like + dislike + add-to-playlist without overlapping `center`.
    let left = row()
        .gap(if compact { 6.0 } else { 8.0 })
        .center_y()
        .child(
            el().role("button")
                .label("Открыть экран трека")
                .focusable(true)
                .on_press(|s: &mut State| s.navigate(Route::Track))
                .child(track_art(
                    tr.art_hex,
                    44.0,
                    radius::MD,
                    s.artwork_for(tr.artwork_url.as_deref()),
                )),
        )
        .child(
            col()
                .w(title_box_w)
                .gap(1.0)
                .child(
                    el().role("button")
                        .label("Открыть экран трека")
                        .focusable(true)
                        .w(title_box_w)
                        .h(19.0)
                        .clip_rounded(0.0)
                        .clip_fade(0.0, 0.0, 14.0, 0.0)
                        .on_press(|s: &mut State| s.navigate(Route::Track))
                        .child(
                            text(tr.title.clone())
                                .font(ty::UI_MEDIUM)
                                .color(rgba(p.text_1))
                                .single_line()
                                .absolute(-s.marquee_offset, 0.0),
                        ),
                )
                .child(el().w(title_box_w).h(16.0).clip_rounded(0.0).child(
                    if let Some(aid) = tr.artist_id {
                        let aname = tr.artist.clone();
                        el().role("button")
                            .label(format!("Открыть артиста {aname}"))
                            .focusable(true)
                            .on_press(move |s: &mut State| s.open_artist(aid, &aname))
                            .child(
                                text(tr.artist.clone())
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .single_line()
                                    .truncate_fade(),
                            )
                    } else {
                        text(tr.artist.clone())
                            .font(ty::CAPTION)
                            .color(rgba(p.text_2))
                            .single_line()
                            .truncate_fade()
                    },
                )),
        )
        .child(icon_btn(
            IconBtn {
                key: "dock-like".into(),
                label: "Нравится",
                glyph: if liked {
                    &icons::HEART_FILL
                } else {
                    &icons::HEART_LINE
                },
                size: 14.0,
                box_size: 26.0,
                fg: rgba(if liked { p.accent } else { p.text_3 }),
                hover_bg: rgba(p.bg_hover),
            },
            move |s| s.toggle_like_id(cur_id),
        ))
        .child(icon_btn(
            IconBtn {
                key: "dock-dislike".into(),
                label: "Не нравится",
                glyph: &icons::THUMBS_DOWN,
                size: 14.0,
                box_size: 26.0,
                fg: if disliked {
                    hex(0xEF4444)
                } else {
                    rgba(p.text_3)
                },
                hover_bg: rgba(p.bg_hover),
            },
            move |s| s.toggle_dislike(cur_id),
        ))
        .child(icon_btn(
            IconBtn {
                key: "dock-add-pl".into(),
                label: "Добавить в плейлист",
                glyph: &icons::PLAYLIST_ADD,
                size: 14.0,
                box_size: 26.0,
                fg: rgba(p.text_3),
                hover_bg: rgba(p.bg_hover),
            },
            |s| {
                let cur = s.current_track().clone();
                s.open_add_to_playlist(cur);
            },
        ));

    let mut center = row().grow(1.0).gap(8.0).center_y();
    if !compact {
        center = center.child(icon_btn(
            IconBtn {
                key: "dock-shuffle".into(),
                label: "Перемешать",
                glyph: &icons::SHUFFLE,
                size: 14.0,
                box_size: 26.0,
                fg: rgba(if s.shuffle { p.accent } else { p.text_3 }),
                hover_bg: rgba(p.bg_hover),
            },
            |s| s.shuffle = !s.shuffle,
        ));
    }
    center = center
        .child(icon_btn(
            IconBtn {
                key: "dock-prev".into(),
                label: "Предыдущий трек",
                glyph: &icons::PREV,
                size: 14.0,
                box_size: 28.0,
                fg: rgba(p.text_1),
                hover_bg: rgba(p.bg_hover),
            },
            |s| s.step_track(-1),
        ))
        .child(
            el().key("play-btn")
                .role("button")
                .label(if s.playing {
                    "Пауза"
                } else {
                    "Играть"
                })
                .focusable(true)
                .size(36.0, 36.0)
                .radius(18.0)
                .fill(rgba(p.accent))
                .hover(rgba(p.accent_hover))
                .shadow(3.0, 12.0, rgba(p.shadow_btn))
                .center()
                .motion(motion::SNAPPY)
                .on_press(|s: &mut State| s.toggle_playing())
                .child(
                    icon(
                        if s.playing {
                            &icons::PAUSE
                        } else {
                            &icons::PLAY
                        },
                        16.0,
                    )
                    .color(rgba(p.accent_ink))
                    .a11y_hidden(),
                ),
        )
        .child(icon_btn(
            IconBtn {
                key: "dock-next".into(),
                label: "Следующий трек",
                glyph: &icons::NEXT,
                size: 14.0,
                box_size: 28.0,
                fg: rgba(p.text_1),
                hover_bg: rgba(p.bg_hover),
            },
            |s| s.step_track(1),
        ));
    let center = center
        .child(
            text(format_duration(
                (tr.duration_sec as f32 * s.progress) as u32,
            ))
            .font(ty::MONO_MICRO)
            .color(rgba(p.text_2))
            .w(36.0),
        )
        .child({
            // Use the live `on_layout`-measured width once available (with 4px edge margin so
            // bars and the 2px playhead never touch or clip past either end).
            let dock_bars_count = if s.dock_wave_w > 28.0 {
                ((s.dock_wave_w - 4.0 + 2.0) / 4.0)
                    .floor()
                    .clamp(16.0, 240.0) as usize
            } else if compact {
                46
            } else if s.karaoke_open {
                138
            } else {
                92
            };
            let dock_bars = active_wave_bars(s, tr.id as u32, dock_bars_count);
            el().grow(1.0)
                .min_w(0.0)
                .clip_rounded(0.0)
                .on_layout(|s: &mut State, r: [f32; 4]| {
                    if r[2] > 24.0 && (s.dock_wave_w - r[2]).abs() > 0.5 {
                        s.dock_wave_w = r[2];
                    }
                })
                .child(waveform_scrubber(
                    p,
                    WaveSpec {
                        key: "dock-wave",
                        bars_count: dock_bars_count,
                        bar_w: 2.0,
                        fixed_gap: Some(2.0),
                        seed: tr.id as u32,
                        custom_bars: dock_bars.as_deref(),
                        height: 30.0,
                        progress: s.progress,
                        style: s.waveform,
                        comments: &[],
                        duration_sec: tr.duration_sec,
                        interactive: true,
                    },
                ))
        })
        .child(
            text(format_duration(tr.duration_sec))
                .font(ty::MONO_MICRO)
                .color(rgba(p.text_3))
                .w(36.0),
        );

    let right = row()
        .gap(8.0)
        .center_y()
        .child(
            el().key("dock-wave-mode")
                .role("button")
                .label("Сменить режим визуализатора")
                .focusable(true)
                .px(7.0)
                .py(4.0)
                .radius(radius::SM)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.set_waveform(s.waveform.next());
                    tx.blur();
                })
                .child(
                    text(s.waveform.label())
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_2)),
                ),
        )
        .child(
            icon(&icons::VOLUME, 14.0)
                .color(rgba(p.text_2))
                .a11y_hidden(),
        )
        .child({
            let vol_w = 64.0;
            el().key("dock-volume")
                .role("slider")
                .label("Громкость")
                .w(vol_w)
                .h(20.0)
                .center_y()
                .on_drag(|s: &mut State, d: &mut Drag, _tx: &mut Tx| {
                    if d.phase == Phase::Up && d.cancelled() {
                        s.set_volume(d.data);
                        return;
                    }
                    if d.phase == Phase::Down {
                        d.data = s.volume;
                    }
                    s.set_volume(d.x / d.w.max(1.0));
                })
                .child(
                    el().w(vol_w)
                        .h(4.0)
                        .radius(2.0)
                        .fill(rgba(p.bg_active))
                        .child(
                            el().w(vol_w * s.volume)
                                .h(4.0)
                                .radius(2.0)
                                .fill(rgba(p.text_1)),
                        ),
                )
        })
        .child(icon_btn_tx(
            IconBtn {
                key: "lyrics-toggle".into(),
                label: "Караоке",
                glyph: &icons::LYRICS,
                size: 15.0,
                box_size: 28.0,
                fg: rgba(if s.karaoke_open { p.accent } else { p.text_2 }),
                hover_bg: rgba(p.bg_hover),
            },
            |s, tx| {
                s.toggle_karaoke();
                tx.blur();
            },
        ))
        .child(icon_btn_tx(
            IconBtn {
                key: "queue-toggle".into(),
                label: "Открыть очередь",
                glyph: &icons::QUEUE,
                size: 15.0,
                box_size: 28.0,
                fg: rgba(if s.queue_open { p.accent } else { p.text_2 }),
                hover_bg: rgba(p.bg_hover),
            },
            |s, tx| {
                s.queue_open = !s.queue_open;
                tx.blur();
            },
        ));

    let sb_w = if s.sidebar_collapsed { 58.0 } else { 224.0 };
    let pad_l = if s.karaoke_open {
        24.0
    } else {
        8.0 + sb_w + 8.0 + 16.0
    };
    let pad_r = if s.karaoke_open {
        24.0
    } else if s.queue_open {
        8.0 + 284.0 + 8.0 + 16.0
    } else {
        8.0 + 16.0
    };
    el().key("player-dock-host")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pl(pad_l)
        .pr(pad_r)
        .pb(22.0)
        .motion(motion::SETTLE)
        .child(
            col()
                .w_full()
                .h_full()
                .child(el().grow(1.0))
                .child(dock.child(left).child(center).child(right)),
        )
}

/// Right-hand `Next up` queue drawer matching OpenCode's recessed side panel craft.
fn queue_drawer(s: &State, p: Palette) -> El {
    let mut list = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .gap(4.0);
    for (i, tr) in s.queue.iter().enumerate() {
        let active = i == s.active_queue_idx;
        list = list.child(
            row()
                .key(format!("q-item-{i}"))
                .role("button")
                .label(tr.title.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .h(52.0)
                .px(8.0)
                .gap(10.0)
                .center_y()
                .radius(radius::MD)
                .clip_rounded(radius::MD)
                .fill(rgba(if active {
                    p.accent_soft
                } else {
                    p.bg_canvas.with_alpha(0)
                }))
                .hover(rgba(p.bg_hover))
                .on_press(move |s: &mut State| s.play_queue_index(i, false))
                .child(track_art(
                    tr.art_hex,
                    36.0,
                    radius::SM,
                    s.artwork_for(tr.artwork_url.as_deref()),
                ))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .clip_rounded(0.0)
                        .gap(1.0)
                        .child(
                            text(tr.title.clone())
                                .font(ty::UI_COMPACT)
                                .color(rgba(if active { p.accent } else { p.text_1 }))
                                .single_line()
                                .truncate_fade(),
                        )
                        .child(
                            text(tr.artist.clone())
                                .font(ty::CAPTION)
                                .color(rgba(p.text_3))
                                .single_line()
                                .truncate_fade(),
                        ),
                )
                .child(
                    text(format_duration(tr.duration_sec))
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_3))
                        .w(38.0),
                ),
        );
    }

    col()
        .key("queue-drawer")
        .w(284.0)
        .h_full()
        .padding(14.0)
        .gap(12.0)
        .radius(radius::CANVAS)
        .clip_rounded(radius::CANVAS)
        .fill(rgba(p.bg_canvas))
        .border(0.5, rgba(p.line_strong))
        .shadow(6.0, 20.0, rgba(p.shadow_panel))
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            icon(&icons::SPARK, 14.0)
                                .color(rgba(p.accent))
                                .a11y_hidden(),
                        )
                        .child(text("Далее").font(ty::UI_SEMIBOLD).color(rgba(p.text_1))),
                )
                .child(icon_btn(
                    IconBtn {
                        key: "queue-close".into(),
                        label: "Закрыть очередь",
                        glyph: &icons::CLOSE,
                        size: 14.0,
                        box_size: 26.0,
                        fg: rgba(p.text_2),
                        hover_bg: rgba(p.bg_hover),
                    },
                    |s| s.queue_open = false,
                )),
        )
        .child(list)
}

/// Two-step sign-in modal matching approved `RustCloud / Stage 4 — Поэтапный вход (RU, Dark)` artboard.
fn auth_modal(s: &State, p: Palette) -> El {
    let step = s.auth_step.min(1);
    let dots = row()
        .gap(6.0)
        .center_y()
        .child(
            el().w(if step == 0 { 22.0 } else { 8.0 })
                .h(5.0)
                .radius(2.5)
                .motion(motion::SNAPPY)
                .fill(rgba(if step == 0 { p.accent } else { p.bg_active }))
                .a11y_hidden(),
        )
        .child(
            el().w(if step == 1 { 22.0 } else { 8.0 })
                .h(5.0)
                .radius(2.5)
                .motion(motion::SNAPPY)
                .fill(rgba(if step == 1 { p.accent } else { p.bg_active }))
                .a11y_hidden(),
        );

    let header = row()
        .w_full()
        .justify_between()
        .center_y()
        .child(dots)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(
                    text(format!("Шаг {} из 2", step + 1))
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_3)),
                )
                .child(icon_btn(
                    IconBtn {
                        key: "auth-close".into(),
                        label: "Закрыть окно входа",
                        glyph: &icons::CLOSE,
                        size: 14.0,
                        box_size: 26.0,
                        fg: rgba(p.text_2),
                        hover_bg: rgba(p.bg_hover),
                    },
                    |s| {
                        s.auth_step = 0;
                        s.auth_modal_open = false;
                    },
                )),
        );

    let err_note = s.auth_error.as_ref().map(|err| {
        text(err.clone())
            .font(ty::MICRO)
            .color(rgba(p.accent))
            .w_full()
            .wrap()
    });

    let body = if step == 0 {
        let mut c = col()
            .w_full()
            .center()
            .gap(16.0)
            .pt(6.0)
            .child(icon(&icons::LOGO, 54.0).color(rgba(p.accent)).a11y_hidden())
            .child(
                col()
                    .w_full()
                    .center()
                    .gap(8.0)
                    .child(
                        text("Войдите в SoundCloud")
                            .font(ty::STAGE_TITLE)
                            .color(rgba(p.text_1)),
                    )
                    .child(
                        text("Откроется защищённое окно браузера. Логин и пароль остаются только на стороне SoundCloud.")
                            .font(ty::CAPTION)
                            .color(rgba(p.text_2))
                            .w_full()
                            .wrap(),
                    ),
            )
            .child(
                el().key("auth-browser-btn")
                    .role("button")
                    .label("Войти через SoundCloud")
                    .focusable(true)
                    .w_full()
                    .h(46.0)
                    .radius(10.0)
                    .fill(rgba(p.accent))
                    .hover(rgba(p.accent_hover))
                    .center()
                    .on_press(|s: &mut State| s.open_browser_signin())
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(
                                icon(&icons::GLOBE, 16.0)
                                    .color(rgba(p.accent_ink))
                                    .a11y_hidden(),
                            )
                            .child(
                                text("Войти через SoundCloud")
                                    .font(ty::UI_SEMIBOLD)
                                    .color(rgba(p.accent_ink))
                                    .a11y_hidden(),
                            ),
                    ),
            );
        if let Some(note) = err_note {
            c = c.child(note);
        }
        c.child(
            el().key("auth-to-step2")
                .role("button")
                .label("Запасной способ по oauth_token")
                .focusable(true)
                .px(10.0)
                .py(6.0)
                .radius(radius::MD)
                .hover(rgba(p.bg_hover))
                .on_press(|s: &mut State| s.auth_step = 1)
                .child(
                    row()
                        .gap(5.0)
                        .center_y()
                        .child(
                            text("Запасной способ по oauth_token")
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(p.text_2))
                                .a11y_hidden(),
                        )
                        .child(
                            icon(&icons::FORWARD, 13.0)
                                .color(rgba(p.text_3))
                                .a11y_hidden(),
                        ),
                ),
        )
        .child(el().w_full().h(0.5).fill(rgba(p.line_subtle)))
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text("Тренды и поиск работают без входа")
                        .font(ty::MICRO)
                        .color(rgba(p.text_3)),
                )
                .child(
                    el().key("auth-guest-btn")
                        .role("button")
                        .label("Как гость")
                        .focusable(true)
                        .px(6.0)
                        .py(4.0)
                        .radius(radius::SM)
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| {
                            s.auth_step = 0;
                            s.auth_modal_open = false;
                        })
                        .child(
                            row()
                                .gap(4.0)
                                .center_y()
                                .child(
                                    text("Как гость")
                                        .font(ty::CAPTION_MEDIUM)
                                        .color(rgba(p.text_1))
                                        .a11y_hidden(),
                                )
                                .child(
                                    icon(&icons::FORWARD, 13.0)
                                        .color(rgba(p.text_2))
                                        .a11y_hidden(),
                                ),
                        ),
                ),
        )
    } else {
        let mut c = col()
            .w_full()
            .gap(14.0)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        el().key("auth-back-step1")
                            .role("button")
                            .label("Назад к окну входа")
                            .focusable(true)
                            .px(6.0)
                            .py(4.0)
                            .radius(radius::SM)
                            .hover(rgba(p.bg_hover))
                            .on_press(|s: &mut State| s.auth_step = 0)
                            .child(
                                row()
                                    .gap(5.0)
                                    .center_y()
                                    .child(
                                        icon(&icons::BACK, 13.0)
                                            .color(rgba(p.text_2))
                                            .a11y_hidden(),
                                    )
                                    .child(
                                        text("Назад к окну входа")
                                            .font(ty::CAPTION_MEDIUM)
                                            .color(rgba(p.text_2))
                                            .a11y_hidden(),
                                    ),
                            ),
                    )
                    .child(
                        el().key("auth-sys-browser-btn")
                            .role("button")
                            .label("Открыть в браузере")
                            .focusable(true)
                            .px(6.0)
                            .py(4.0)
                            .radius(radius::SM)
                            .hover(rgba(p.bg_hover))
                            .on_press(|s: &mut State| s.open_system_browser_signin())
                            .child(
                                row()
                                    .gap(4.0)
                                    .center_y()
                                    .child(
                                        text("Браузер")
                                            .font(ty::CAPTION_MEDIUM)
                                            .color(rgba(p.text_2))
                                            .a11y_hidden(),
                                    )
                                    .child(
                                        icon(&icons::EXTERNAL, 12.0)
                                            .color(rgba(p.text_3))
                                            .a11y_hidden(),
                                    ),
                            ),
                    ),
            )
            .child(
                col()
                    .gap(6.0)
                    .child(
                        text("Вход по oauth_token")
                            .font(ty::HERO_TITLE)
                            .color(rgba(p.text_1)),
                    )
                    .child(
                        text("1. Войдите в браузере на soundcloud.com\n2. F12 → Application → Cookies → oauth_token\n3. Скопируйте значение и нажмите «Вставить»")
                            .font(ty::CAPTION)
                            .color(rgba(p.text_2))
                            .w_full()
                            .wrap(),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .gap(8.0)
                    .child(
                        text("Значение cookie")
                            .font(ty::CAPTION_MEDIUM)
                            .color(rgba(p.text_2)),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                row()
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .h(40.0)
                                    .px(12.0)
                                    .center_y()
                                    .radius(radius::LG)
                                    .fill(rgba(p.bg_elevated))
                                    .border(0.6, rgba(p.line_strong))
                                    .clip_rounded(radius::LG)
                                    .on_press(|_: &mut State, tx: &mut Tx| {
                                        tx.focus("auth-oauth-input", false);
                                    })
                                    .child(
                                        secret_input(&s.oauth_input, ty::MONO_DATA)
                                            .key("auth-oauth-input")
                                            .label("SoundCloud OAuth токен")
                                            .grow(1.0)
                                            .min_w(0.0)
                                            .color(rgba(p.text_1))
                                            .placeholder("2-xxxxxx-xxxxxxxx", rgba(p.text_3))
                                            .on_secret_edit(|s: &mut State| &mut s.oauth_input)
                                            .on_submit(|s: &mut State, _| s.submit_oauth_token()),
                                    ),
                            )
                            .child(pill_btn(
                                p,
                                "auth-paste-btn",
                                "Вставить",
                                false,
                                40.0,
                                |s| s.connect_oauth_from_clipboard(),
                            )),
                    )
                    .child(
                        el().key("auth-connect-btn")
                            .role("button")
                            .label("Подключить аккаунт")
                            .focusable(true)
                            .w_full()
                            .h(44.0)
                            .radius(10.0)
                            .fill(rgba(p.accent))
                            .hover(rgba(p.accent_hover))
                            .center()
                            .on_press(|s: &mut State| s.submit_oauth_token())
                            .child(
                                text("Подключить аккаунт")
                                    .font(ty::UI_SEMIBOLD)
                                    .color(rgba(p.accent_ink))
                                    .a11y_hidden(),
                            ),
                    ),
            );
        if let Some(note) = err_note {
            c = c.child(note);
        }
        c.child(
            row()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .center_y()
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .child(
                    icon(&icons::LOCK, 14.0)
                        .color(rgba(p.status_ok))
                        .a11y_hidden(),
                )
                .child(
                    text("Токен хранится только в Диспетчере учётных данных Windows.")
                        .font(ty::MICRO)
                        .color(rgba(p.text_2))
                        .grow(1.0)
                        .wrap(),
                ),
        )
    };

    el().key("auth-modal")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(rgba(p.scrim))
        .center()
        .child(
            col()
                .key("auth-card")
                .w(440.0)
                .padding(24.0)
                .gap(16.0)
                .radius(14.0)
                .fill(rgba(p.bg_canvas))
                .border(0.7, rgba(p.line_strong))
                .shadow(16.0, 48.0, rgba(p.shadow_dock))
                .child(header)
                .child(body),
        )
}

fn oauth_settings_row(s: &State, p: Palette) -> El {
    let status = if let Some(ref user) = s.auth_user {
        format!("Подключено как @{user} · Диспетчер Windows")
    } else if let Some(ref err) = s.auth_error {
        err.clone()
    } else {
        "Резервный вход по токену".to_owned()
    };

    let controls = if s.auth_user.is_some() {
        pill_btn(
            p,
            "oauth-disconnect",
            "Отключить",
            false,
            32.0,
            |s| {
                s.disconnect_oauth();
            },
        )
    } else {
        row()
            .gap(8.0)
            .center_y()
            .child(
                row()
                    .w(168.0)
                    .min_w(0.0)
                    .h(32.0)
                    .px(10.0)
                    .center_y()
                    .radius(radius::MD)
                    .fill(rgba(p.bg_canvas))
                    .border(0.5, rgba(p.line_strong))
                    .clip_rounded(radius::MD)
                    .on_press(|_: &mut State, tx: &mut Tx| {
                        tx.focus("oauth-input", false);
                    })
                    .child(
                        secret_input(&s.oauth_input, ty::MONO_DATA)
                            .key("oauth-input")
                            .label("SoundCloud OAuth токен")
                            .grow(1.0)
                            .min_w(0.0)
                            .color(rgba(p.text_1))
                            .placeholder("oauth_token", rgba(p.text_3))
                            .on_secret_edit(|s: &mut State| &mut s.oauth_input)
                            .on_submit(|s: &mut State, _| s.submit_oauth_token()),
                    ),
            )
            .child(pill_btn(
                p,
                "oauth-connect",
                "Подключить",
                true,
                32.0,
                |s| {
                    s.submit_oauth_token();
                },
            ))
    };

    row()
        .w_full()
        .min_h(52.0)
        .px(14.0)
        .py(10.0)
        .gap(16.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Сессия SoundCloud")
                        .font(ty::UI_MEDIUM)
                        .color(rgba(p.text_1)),
                )
                .child(
                    text(status)
                        .font(ty::CAPTION)
                        .color(rgba(if s.auth_error.is_some() {
                            p.accent
                        } else {
                            p.text_3
                        }))
                        .single_line()
                        .truncate_fade(),
                ),
        )
        .child(controls)
}

type PaletteAction = (&'static str, &'static str, fn(&mut State));

/// `Ctrl+K` glassmorphic Command Palette (`A3`) with live debounced SoundCloud search + `/resolve` URL preview.
pub(crate) fn command_palette(s: &State, p: Palette) -> El {
    let query = s.search_input.text.trim();
    let is_url = is_soundcloud_url(query);
    let is_loading = s.search_loading || (is_url && s.resolve_loading);
    let row_enter = Transition::offset(0.0, 6.0).combined(Transition::opacity());
    let req_key = s.search_req_id;
    let mut stagger_i: usize = 0;
    let mut list = col().w_full().gap(6.0);

    if let Some(ref resolved) = s.resolved_item {
        let (tag, title, sub, art_hex, art_url, btn_label) = match resolved {
            UiResolved::Track(tr) => (
                "Трек",
                tr.title.clone(),
                format!("{}  ·  {}", tr.artist, format_duration(tr.duration_sec)),
                tr.art_hex,
                tr.artwork_url.as_deref(),
                "Слушать",
            ),
            UiResolved::Artist(art) => (
                "Артист",
                art.username.clone(),
                format!(
                    "{} подписчиков  ·  {} треков",
                    format_compact(art.followers),
                    art.track_count
                ),
                art.accent_hex,
                art.avatar_url.as_deref(),
                "Открыть",
            ),
            UiResolved::Playlist(mix) => (
                "Плейлист",
                mix.title.clone(),
                format!("{}  ·  {} треков", mix.subtitle, mix.tracks.len()),
                mix.accent_hex,
                mix.artwork_url.as_deref(),
                "Открыть",
            ),
        };
        list = list.child(
            text("Найдено по ссылке")
                .font(ty::CAPTION_MEDIUM)
                .color(rgba(p.text_2)),
        );
        list = list.child(
            row()
                .key(format!("resolve-preview-card-{}", s.resolve_req_id))
                .role("button")
                .label(title.clone())
                .focusable(true)
                .w_full()
                .padding(12.0)
                .gap(14.0)
                .center_y()
                .radius(radius::XL)
                .fill(rgba(p.accent.with_alpha(26)))
                .border(0.75, rgba(p.accent.with_alpha(90)))
                .hover(rgba(p.accent.with_alpha(38)))
                .transition(row_enter)
                .on_press(|s: &mut State| s.open_resolved())
                .child(track_art(art_hex, 58.0, radius::LG, s.artwork_for(art_url)))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            row().child(
                                el().px(7.0)
                                    .py(2.0)
                                    .radius(radius::SM)
                                    .fill(rgba(p.accent.with_alpha(52)))
                                    .child(text(tag).font(ty::MICRO).color(rgba(p.accent))),
                            ),
                        )
                        .child(
                            text(title)
                                .font(ty::SECTION_TITLE)
                                .color(rgba(p.text_1))
                                .single_line()
                                .truncate_fade(),
                        )
                        .child(
                            text(sub)
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_2))
                                .single_line(),
                        ),
                )
                .child(
                    el().px(18.0)
                        .h(34.0)
                        .radius(17.0)
                        .center()
                        .fill(rgba(p.accent))
                        .shadow(2.0, 10.0, rgba(p.shadow_btn))
                        .child(
                            text(btn_label)
                                .font(ty::UI_MEDIUM)
                                .color(rgba(p.accent_ink)),
                        ),
                ),
        );
    } else if is_url && s.resolve_loading {
        list = list.child(
            el().w_full()
                .px(12.0)
                .py(18.0)
                .radius(radius::XL)
                .fill(rgba(p.accent.with_alpha(16)))
                .border(0.5, rgba(p.accent.with_alpha(56)))
                .child(
                    text("Открываем ссылку SoundCloud...")
                        .font(ty::UI_MEDIUM)
                        .color(rgba(p.text_2)),
                ),
        );
    } else if let Some(ref err) = s.resolve_error {
        list = list.child(
            el().w_full()
                .px(12.0)
                .py(12.0)
                .radius(radius::LG)
                .fill(hex_alpha(0xEF4444, 24))
                .border(0.5, hex_alpha(0xEF4444, 80))
                .child(text(err.clone()).font(ty::CAPTION).color(hex(0xF87171))),
        );
    } else if !query.is_empty()
        && (!s.search_results.is_empty()
            || !s.search_artists.is_empty()
            || !s.search_playlists.is_empty())
    {
        if !s.search_results.is_empty() {
            list = list.child(
                text("Треки")
                    .key(format!("sr-hdr-t-{req_key}"))
                    .font(ty::MICRO)
                    .color(rgba(p.text_3))
                    .pl(8.0)
                    .pt(2.0)
                    .transition(Transition::opacity()),
            );
            for (i, tr) in s.search_results.iter().take(3).enumerate() {
                let delay = stagger_i as f32 * 0.022;
                stagger_i += 1;
                list = list.child(
                    row()
                        .key(format!("sr-{req_key}-{i}"))
                        .role("button")
                        .label(tr.title.clone())
                        .focusable(true)
                        .w_full()
                        .h(42.0)
                        .px(10.0)
                        .gap(10.0)
                        .center_y()
                        .radius(radius::MD)
                        .hover(rgba(p.bg_hover))
                        .transition(row_enter)
                        .enter_delay(delay)
                        .on_press(move |s: &mut State| s.play_search_result(i))
                        .child(track_art(
                            tr.art_hex,
                            28.0,
                            radius::SM,
                            s.artwork_for(tr.artwork_url.as_deref()),
                        ))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(tr.title.clone())
                                        .font(ty::UI_MEDIUM)
                                        .color(rgba(p.text_1))
                                        .single_line()
                                        .truncate_fade(),
                                )
                                .child(
                                    text(tr.artist.clone())
                                        .font(ty::CAPTION)
                                        .color(rgba(p.text_3))
                                        .single_line()
                                        .truncate_fade(),
                                ),
                        )
                        .child(
                            text(format_duration(tr.duration_sec))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_3)),
                        ),
                );
            }
        }
        if !s.search_artists.is_empty() {
            list = list.child(el().w_full().h(0.5).my(2.0).fill(rgba(p.line_subtle)));
            list = list.child(
                text("Артисты")
                    .key(format!("sr-hdr-a-{req_key}"))
                    .font(ty::MICRO)
                    .color(rgba(p.text_3))
                    .pl(8.0)
                    .transition(Transition::opacity()),
            );
            for (i, art) in s.search_artists.iter().take(3).enumerate() {
                let delay = stagger_i as f32 * 0.022;
                stagger_i += 1;
                let aid = art.id;
                let aname = art.username.clone();
                let av = if let Some(img) = s.artwork_for(art.avatar_url.as_deref()) {
                    el().size(28.0, 28.0)
                        .radius(14.0)
                        .clip_rounded(14.0)
                        .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
                } else {
                    el().size(28.0, 28.0)
                        .radius(14.0)
                        .fill(hex_alpha(art.accent_hex, 48))
                        .border(0.75, hex_alpha(art.accent_hex, 120))
                        .center()
                        .child(
                            icon(&icons::USER, 13.0)
                                .color(hex_alpha(art.accent_hex, 230))
                                .a11y_hidden(),
                        )
                };
                list = list.child(
                    row()
                        .key(format!("sr-art-{req_key}-{i}"))
                        .role("button")
                        .label(art.username.clone())
                        .focusable(true)
                        .w_full()
                        .h(40.0)
                        .px(10.0)
                        .gap(10.0)
                        .center_y()
                        .radius(radius::MD)
                        .hover(rgba(p.bg_hover))
                        .transition(row_enter)
                        .enter_delay(delay)
                        .on_press(move |s: &mut State| {
                            s.palette_open = false;
                            s.open_artist(aid, &aname);
                        })
                        .child(av)
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(art.username.clone())
                                        .font(ty::UI_MEDIUM)
                                        .color(rgba(p.text_1))
                                        .single_line()
                                        .truncate_fade(),
                                )
                                .child(
                                    text(format!(
                                        "{} подп. · {} треков",
                                        format_compact(art.followers),
                                        art.track_count
                                    ))
                                    .font(ty::MONO_MICRO)
                                    .color(rgba(p.text_3)),
                                ),
                        ),
                );
            }
        }
        if !s.search_playlists.is_empty() {
            list = list.child(el().w_full().h(0.5).my(2.0).fill(rgba(p.line_subtle)));
            list = list.child(
                text("Плейлисты")
                    .key(format!("sr-hdr-p-{req_key}"))
                    .font(ty::MICRO)
                    .color(rgba(p.text_3))
                    .pl(8.0)
                    .transition(Transition::opacity()),
            );
            for (i, pl) in s.search_playlists.iter().take(3).enumerate() {
                let delay = stagger_i as f32 * 0.022;
                stagger_i += 1;
                let pl_clone = pl.clone();
                list = list.child(
                    row()
                        .key(format!("sr-pl-{req_key}-{i}"))
                        .role("button")
                        .label(pl.title.clone())
                        .focusable(true)
                        .w_full()
                        .h(40.0)
                        .px(10.0)
                        .gap(10.0)
                        .center_y()
                        .radius(radius::MD)
                        .hover(rgba(p.bg_hover))
                        .transition(row_enter)
                        .enter_delay(delay)
                        .on_press(move |s: &mut State| {
                            s.palette_open = false;
                            s.open_playlist(&pl_clone);
                        })
                        .child(track_art(
                            pl.color_hex,
                            28.0,
                            radius::SM,
                            s.artwork_for(pl.artwork_url.as_deref()),
                        ))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(pl.title.clone())
                                        .font(ty::UI_MEDIUM)
                                        .color(rgba(p.text_1))
                                        .single_line()
                                        .truncate_fade(),
                                )
                                .child(
                                    text(format!("{} треков", pl.track_count))
                                        .font(ty::MONO_MICRO)
                                        .color(rgba(p.text_3)),
                                ),
                        )
                        .child(
                            icon(&icons::PLAYLIST_ICON, 13.0)
                                .color(rgba(p.text_3))
                                .a11y_hidden(),
                        ),
                );
            }
        }
    } else {
        let actions: [PaletteAction; 4] = [
            ("Перейти на Главную", "Экран", |s| {
                s.navigate(Route::Home)
            }),
            (
                "Перейти в Ленту подписок",
                "Экран",
                |s| s.navigate(Route::Feed),
            ),
            (
                "Перейти в Библиотеку",
                "Экран",
                |s| s.navigate(Route::Library),
            ),
            (
                "Открыть «Сейчас играет»",
                "Плеер",
                |s| s.navigate(Route::Track),
            ),
        ];
        for (i, (label, tag, action)) in actions.into_iter().enumerate() {
            list = list.child(
                row()
                    .key(format!("cmd-{i}"))
                    .role("button")
                    .label(label)
                    .focusable(true)
                    .w_full()
                    .h(36.0)
                    .px(12.0)
                    .justify_between()
                    .center_y()
                    .radius(radius::MD)
                    .hover(rgba(p.bg_hover))
                    .on_press(action)
                    .child(text(label).font(ty::UI_MEDIUM).color(rgba(p.text_1)))
                    .child(text(tag).font(ty::MONO_MICRO).color(rgba(p.text_3))),
            );
        }
    }

    let mut modal = col()
        .key("palette-card")
        .w(580.0)
        .padding(12.0)
        .gap(10.0)
        .radius(radius::DOCK)
        .fill(rgba(p.bg_canvas))
        .border(0.75, rgba(p.line_strong))
        .shadow(16.0, 44.0, rgba(p.shadow_dock))
        .motion(motion::SETTLE)
        .transition(
            Transition::scale(0.96)
                .combined(Transition::offset(0.0, -10.0))
                .combined(Transition::opacity()),
        )
        .transition_motion(
            Curve::tween(0.18, Easing::EASE_OUT),
            Curve::tween(0.12, Easing::EASE_IN),
        );
    if !s.eco_background && !s.auto_eco {
        modal = modal.backdrop_blur(22.0);
    }

    // Subtle 2px gliding accent hairline inside the search bar while results/URL load.
    let mut search_bar = row()
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .radius(radius::LG)
        .fill(rgba(p.bg_elevated))
        .border(
            if is_url { 0.75 } else { 0.5 },
            if is_url {
                rgba(p.accent.with_alpha(140))
            } else {
                rgba(p.line_subtle)
            },
        )
        .clip_rounded(radius::LG)
        .child(
            icon(if is_url { &icons::LINK } else { &icons::SEARCH }, 15.0)
                .color(rgba(p.accent))
                .a11y_hidden(),
        )
        .child(
            text_input(&s.search_input, ty::UI)
                .key("palette-search")
                .label("Поиск SoundCloud")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(rgba(p.text_1))
                .placeholder(
                    "Поиск треков, артистов или URL SoundCloud...",
                    rgba(p.text_3),
                )
                .on_edit(|s: &mut State| &mut s.search_input)
                .on_input_change(|s: &mut State, _| s.queue_search())
                .on_submit(|s: &mut State, _| s.submit_search_now()),
        )
        .child(
            el().px(6.0)
                .py(3.0)
                .radius(radius::SM)
                .fill(rgba(p.bg_canvas))
                .border(0.5, rgba(p.line_subtle))
                .child(text("Esc").font(ty::MONO_MICRO).color(rgba(p.text_3))),
        );
    if is_loading && !s.auto_eco {
        let phase = (s.clock_secs * 1.15).fract() as f32;
        let x = -140.0 + phase * 696.0;
        search_bar = search_bar.child(
            el().key("palette-loading-bar")
                .absolute(x, 42.0)
                .w(140.0)
                .h(2.0)
                .radius(1.0)
                .fill(rgba(p.accent.with_alpha(220)))
                .transition(Transition::opacity())
                .a11y_hidden(),
        );
    }

    el().key("command-palette")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(rgba(p.scrim))
        .center()
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.16, Easing::EASE_OUT),
            Curve::tween(0.12, Easing::EASE_IN),
        )
        .on_press(|s: &mut State| s.palette_open = false)
        .child(modal.child(search_bar).child(list))
}

/// Output audio device dropdown menu (`B4`) showing full untruncated device names + smooth reveal.
fn audio_device_dropdown(s: &State, p: Palette) -> El {
    let selected_label = s
        .output_device
        .clone()
        .unwrap_or_else(|| "Авто (системное по умолчанию)".to_owned());

    let trigger_live = row()
        .key("audio-dev-trigger")
        .role("button")
        .label("Выбрать устройство вывода")
        .focusable(true)
        .w(306.0)
        .h(34.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(radius::MD)
        .fill(rgba(p.bg_canvas))
        .border(
            if s.audio_dropdown_open { 0.75 } else { 0.5 },
            rgba(if s.audio_dropdown_open {
                p.accent.with_alpha(150)
            } else {
                p.line_strong
            }),
        )
        .hover(rgba(p.bg_hover))
        .on_press(|s: &mut State| s.audio_dropdown_open = !s.audio_dropdown_open)
        .child(
            icon(&icons::VOLUME, 14.0)
                .color(rgba(p.accent))
                .a11y_hidden(),
        )
        .child(
            text(selected_label)
                .font(ty::CAPTION_MEDIUM)
                .color(rgba(p.text_1))
                .single_line()
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            icon(&icons::CHEVRON_DOWN, 14.0)
                .color(rgba(p.text_2))
                .a11y_hidden(),
        );

    // Fixed 306×34 trigger inside the row; the floating menu renders above Equalizer in Playback.
    row()
        .w_full()
        .px(14.0)
        .py(12.0)
        .gap(16.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Устройство вывода")
                        .font(ty::UI_MEDIUM)
                        .color(rgba(p.text_1)),
                )
                .child(
                    text("Применится при следующем старте трека.")
                        .font(ty::CAPTION)
                        .color(rgba(p.text_3)),
                ),
        )
        .child(trigger_live)
}

fn audio_device_menu(s: &State, p: Palette) -> El {
    let mut menu = col()
        .key("audio-dev-menu")
        .w(306.0)
        .padding(6.0)
        .gap(2.0)
        .radius(radius::LG)
        .fill(rgba(p.bg_dock.with_alpha(255)))
        .border(0.75, rgba(p.line_strong))
        .shadow(10.0, 26.0, rgba(p.shadow_dock))
        .motion(motion::SNAPPY);

    let def_sel = s.output_device.is_none();
    menu = menu.child(
        row()
            .key("dev-opt-auto")
            .role("button")
            .label("Авто (системное по умолчанию)")
            .focusable(true)
            .w_full()
            .min_h(32.0)
            .px(10.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .radius(radius::MD)
            .fill(rgba(if def_sel {
                p.accent_soft
            } else {
                p.bg_active.with_alpha(0)
            }))
            .hover(rgba(p.bg_hover))
            .on_press(|s: &mut State| {
                s.set_output_device(None);
                s.audio_dropdown_open = false;
            })
            .child(
                text("Авто (системное по умолчанию)")
                    .font(if def_sel {
                        ty::CAPTION_MEDIUM
                    } else {
                        ty::CAPTION
                    })
                    .color(rgba(if def_sel { p.text_1 } else { p.text_2 }))
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                icon(&icons::CHECK, 13.0)
                    .color(rgba(if def_sel {
                        p.accent
                    } else {
                        p.accent.with_alpha(0)
                    }))
                    .a11y_hidden(),
            ),
    );
    for (i, dev) in s.output_devices.iter().enumerate() {
        let sel = s.output_device.as_deref() == Some(dev.as_str());
        let dev_owned = dev.clone();
        menu = menu.child(
            row()
                .key(format!("dev-opt-{i}"))
                .role("button")
                .label(dev.clone())
                .focusable(true)
                .w_full()
                .min_h(32.0)
                .px(10.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .radius(radius::MD)
                .fill(rgba(if sel {
                    p.accent_soft
                } else {
                    p.bg_active.with_alpha(0)
                }))
                .hover(rgba(p.bg_hover))
                .on_press(move |s: &mut State| {
                    s.set_output_device(Some(dev_owned.clone()));
                    s.audio_dropdown_open = false;
                })
                .child(
                    text(dev.clone())
                        .font(if sel { ty::CAPTION_MEDIUM } else { ty::CAPTION })
                        .color(rgba(if sel { p.text_1 } else { p.text_2 }))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    icon(&icons::CHECK, 13.0)
                        .color(rgba(if sel {
                            p.accent
                        } else {
                            p.accent.with_alpha(0)
                        }))
                        .a11y_hidden(),
                ),
        );
    }
    menu
}

/// Software-rendered anti-aliased multi-segment donut ring (pure Rust, zero unsafe).
fn storage_donut_pixels(covers: u64, offline: u64, db: u64, p: Palette) -> rune::Pixels {
    const SZ: u32 = 232;
    let c_track = [p.bg_active.r, p.bg_active.g, p.bg_active.b];
    let c_cov = [p.accent.r, p.accent.g, p.accent.b];
    let c_off = [0x2D_u8, 0x8A_u8, 0x7E_u8];
    let c_db = [0x7A_u8, 0x68_u8, 0xC8_u8];

    // Give tiny non-zero slices a readable 4% minimum visual arc, then renormalize.
    let raw = [covers as f32, offline as f32, db as f32];
    let colors = [c_cov, c_off, c_db];
    let total: f32 = raw.iter().sum();
    let mut fracs = [0.0_f32; 3];
    if total > 0.0 {
        for i in 0..3 {
            if raw[i] > 0.0 {
                fracs[i] = (raw[i] / total).max(0.045);
            }
        }
        let norm: f32 = fracs.iter().sum();
        for f in &mut fracs {
            *f /= norm;
        }
    }
    let active_segs = fracs.iter().filter(|&&f| f > 0.0).count();
    let tau = std::f32::consts::TAU;
    let gap = if active_segs > 1 { 0.055 } else { 0.0 };
    let mut spans: Vec<(f32, f32, [u8; 3])> = Vec::with_capacity(3);
    let mut cursor = 0.0_f32;
    for i in 0..3 {
        if fracs[i] > 0.0 {
            let sweep = fracs[i] * tau;
            let a0 = cursor + gap * 0.5;
            let a1 = cursor + sweep - gap * 0.5;
            if a1 > a0 {
                spans.push((a0, a1, colors[i]));
            }
            cursor += sweep;
        }
    }

    let half = SZ as f32 * 0.5;
    let r_outer = half * 0.96;
    let r_inner = half * 0.78;
    let mut buf = vec![0_u8; (SZ * SZ * 4) as usize];
    for py in 0..SZ {
        for px in 0..SZ {
            let dx = px as f32 + 0.5 - half;
            let dy = py as f32 + 0.5 - half;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_a = ((r_outer - dist + 0.75).clamp(0.0, 1.0))
                * ((dist - r_inner + 0.75).clamp(0.0, 1.0));
            if ring_a <= 0.001 {
                continue;
            }
            // Start angle at 12 o'clock and go clockwise.
            let mut ang = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
            if ang < 0.0 {
                ang += tau;
            }
            let mut rgb = c_track;
            let mut alpha = ring_a * 0.75;
            for &(a0, a1, col_rgb) in &spans {
                if ang >= a0 && ang <= a1 {
                    let edge = ((ang - a0) * dist).min((a1 - ang) * dist);
                    let seg_a = (edge + 0.5).clamp(0.0, 1.0);
                    rgb = col_rgb;
                    alpha = ring_a * seg_a;
                    break;
                }
            }
            let off = ((py * SZ + px) * 4) as usize;
            buf[off] = rgb[0];
            buf[off + 1] = rgb[1];
            buf[off + 2] = rgb[2];
            buf[off + 3] = (alpha * 255.0).round() as u8;
        }
    }
    rune::Pixels::from_rgba(SZ, SZ, buf)
}

/// Telegram-inspired Storage & Cache manager (`B5`) with proportional donut and EQ-style sliders.
fn storage_settings_panel(s: &State, p: Palette) -> El {
    let st = s.storage_stats;
    let total = st.total_bytes().max(1);
    let pct = |b: u64| ((b as f64 / total as f64) * 100.0).round() as u32;
    let covers_pct = pct(st.covers_bytes);
    let offline_pct = pct(st.offline_bytes);
    let db_pct = pct(st.db_bytes);
    let sel_bytes = (if s.storage_chk_covers {
        st.covers_bytes
    } else {
        0
    })
    .saturating_add(if s.storage_chk_offline {
        st.offline_bytes
    } else {
        0
    });

    let donut_pixels = storage_donut_pixels(st.covers_bytes, st.offline_bytes, st.db_bytes, p);
    let ring_card = col()
        .w_full()
        .padding(18.0)
        .gap(16.0)
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_elevated))
        .border(0.5, rgba(p.line_subtle))
        .child(
            row()
                .w_full()
                .gap(22.0)
                .center_y()
                .child(
                    el().size(116.0, 116.0)
                        .radius(58.0)
                        .center()
                        .child(
                            el().absolute(0.0, 0.0)
                                .size(116.0, 116.0)
                                .pixels_fit(&donut_pixels, rune::SurfaceFit::Fill)
                                .a11y_hidden(),
                        )
                        .child(
                            col()
                                .center()
                                .gap(2.0)
                                .child(
                                    text(format_bytes_ru(st.total_bytes()))
                                        .font(ty::HERO_TITLE)
                                        .color(rgba(p.text_1)),
                                )
                                .child(text("занято").font(ty::MONO_MICRO).color(rgba(p.text_3))),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(10.0)
                        .child(storage_cat_row(
                            p,
                            "st-chk-covers",
                            "Обложки и аудио-кэш",
                            &format!("{} · {covers_pct}%", format_bytes_ru(st.covers_bytes)),
                            p.accent,
                            s.storage_chk_covers,
                            Some(|s: &mut State| s.storage_chk_covers = !s.storage_chk_covers),
                        ))
                        .child(storage_cat_row(
                            p,
                            "st-chk-offline",
                            "Офлайн-загрузки",
                            &format!("{} · {offline_pct}%", format_bytes_ru(st.offline_bytes)),
                            rustcloud_theme::Rgba::from_hex(0x2D8A7E),
                            s.storage_chk_offline,
                            Some(|s: &mut State| s.storage_chk_offline = !s.storage_chk_offline),
                        ))
                        .child(storage_cat_row(
                            p,
                            "st-chk-db",
                            "База метаданных",
                            &format!("{} · {db_pct}%", format_bytes_ru(st.db_bytes)),
                            rustcloud_theme::Rgba::from_hex(0x7A68C8),
                            false,
                            None,
                        ))
                        .child(
                            row()
                                .key("st-clear-btn")
                                .role("button")
                                .label("Очистить выбранное")
                                .focusable(true)
                                .w_full()
                                .h(34.0)
                                .gap(8.0)
                                .center()
                                .radius(radius::MD)
                                .fill(rgba(if sel_bytes > 0 { p.accent } else { p.bg_active }))
                                .hover(rgba(if sel_bytes > 0 {
                                    p.accent_hover
                                } else {
                                    p.bg_hover
                                }))
                                .on_press(|s: &mut State| s.clear_selected_storage())
                                .child(
                                    icon(&icons::TRASH, 14.0)
                                        .color(rgba(if sel_bytes > 0 {
                                            p.accent_ink
                                        } else {
                                            p.text_3
                                        }))
                                        .a11y_hidden(),
                                )
                                .child(
                                    text(format!(
                                        "Очистить выбранное · {}",
                                        format_bytes_ru(sel_bytes)
                                    ))
                                    .font(ty::CAPTION_MEDIUM)
                                    .color(rgba(
                                        if sel_bytes > 0 {
                                            p.accent_ink
                                        } else {
                                            p.text_3
                                        },
                                    )),
                                ),
                        ),
                ),
        );

    // Magnetic faders matching `eq_fader_bay` + transitions.dev (instant drag, spring snap on release).
    let limit_ratio = ((s.storage_limit_gb - 2.0) / 6.0).clamp(0.0, 1.0);
    let ret_ratio = (s.storage_retention_idx as f32 / 3.0).clamp(0.0, 1.0);
    let limit_drag = s.storage_drag_key == Some("st-limit-slider");
    let ret_drag = s.storage_drag_key == Some("st-ret-slider");
    let limits_card = col()
        .w_full()
        .padding(18.0)
        .gap(16.0)
        .radius(radius::CANVAS)
        .fill(rgba(p.bg_elevated))
        .border(0.5, rgba(p.line_subtle))
        .child(eq_style_h_slider(
            p,
            "st-limit-slider",
            "Максимальный размер кэша",
            &format!("{:.0} ГБ", s.storage_limit_gb.round().clamp(2.0, 8.0)),
            limit_ratio,
            limit_drag,
            &["2", "4", "6", "8"],
            &[0.0, 0.333, 0.666, 1.0],
            |s, phase, ratio| match phase {
                Phase::Down => {
                    s.storage_drag_key = Some("st-limit-slider");
                    s.storage_limit_gb = magnetic_storage_limit_gb(ratio);
                }
                Phase::Move => {
                    s.storage_limit_gb = magnetic_storage_limit_gb(ratio);
                }
                Phase::Up => {
                    s.storage_drag_key = None;
                    s.set_cache_limit_gb(magnetic_storage_limit_gb(ratio));
                }
            },
        ))
        .child(eq_style_h_slider(
            p,
            "st-ret-slider",
            "Хранение неиспользуемых файлов",
            retention_label(s.storage_retention_idx),
            ret_ratio,
            ret_drag,
            &["3 дн", "1 нед", "1 мес", "Всегда"],
            &[0.0, 0.333, 0.666, 1.0],
            |s, phase, ratio| match phase {
                Phase::Down => {
                    s.storage_drag_key = Some("st-ret-slider");
                    s.storage_retention_idx = magnetic_retention_idx(ratio);
                }
                Phase::Move => {
                    s.storage_retention_idx = magnetic_retention_idx(ratio);
                }
                Phase::Up => {
                    s.storage_drag_key = None;
                    s.storage_retention_idx = magnetic_retention_idx(ratio);
                }
            },
        ));

    let mut panel = col()
        .w_full()
        .gap(18.0)
        .child(ring_card)
        .child(
            text("Ограничения кэша")
                .font(ty::SECTION_TITLE)
                .color(rgba(p.text_1)),
        )
        .child(limits_card);
    if !s.offline_list.is_empty() {
        let mut off_card = col()
            .w_full()
            .radius(radius::LG)
            .fill(rgba(p.bg_elevated))
            .border(0.5, rgba(p.line_subtle));
        for (i, (tid, title, artist, size)) in s.offline_list.iter().enumerate() {
            let id_copy = *tid;
            let r = row()
                .key(format!("off-mgr-{tid}"))
                .w_full()
                .px(16.0)
                .py(11.0)
                .gap(10.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(title.clone())
                                .font(ty::UI_MEDIUM)
                                .color(rgba(p.text_1))
                                .single_line()
                                .truncate_fade(),
                        )
                        .child(
                            text(artist.clone())
                                .font(ty::CAPTION)
                                .color(rgba(p.text_2))
                                .single_line()
                                .truncate_fade(),
                        ),
                )
                .child(
                    text(format_bytes_ru(*size))
                        .font(ty::MONO_MICRO)
                        .color(rgba(p.text_3)),
                )
                .child(icon_btn(
                    IconBtn {
                        key: format!("off-del-{tid}"),
                        label: "Удалить офлайн-трек",
                        glyph: &icons::TRASH,
                        size: 13.0,
                        box_size: 28.0,
                        fg: rgba(p.text_3),
                        hover_bg: rgba(p.bg_hover),
                    },
                    move |s| s.send_cmd(BackendCmd::DeleteOfflineTrack(id_copy)),
                ));
            off_card = off_card.child(r);
            if i + 1 < s.offline_list.len() {
                off_card =
                    off_card.child(el().w_full().h(0.5).fill(rgba(p.line_subtle)).a11y_hidden());
            }
        }
        panel = panel
            .child(
                text(format!("Офлайн-треки ({})", s.offline_list.len()))
                    .font(ty::SECTION_TITLE)
                    .color(rgba(p.text_1)),
            )
            .child(off_card);
    }
    panel
}

fn storage_cat_row(
    p: Palette,
    key: &'static str,
    title: &str,
    meta: &str,
    color: rustcloud_theme::Rgba,
    checked: bool,
    on_toggle: Option<fn(&mut State)>,
) -> El {
    let chk_box = el()
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(rgba(if checked { color } else { p.bg_canvas }))
        .border(1.0, rgba(if checked { color } else { p.line_strong }))
        .center()
        .child(
            icon(&icons::CHECK, 10.0)
                .color(rgba(if checked {
                    p.accent_ink
                } else {
                    p.accent_ink.with_alpha(0)
                }))
                .a11y_hidden(),
        );
    let mut r = row()
        .key(key)
        .w_full()
        .gap(10.0)
        .center_y()
        .child(chk_box)
        .child(
            text(title)
                .font(ty::UI_MEDIUM)
                .color(rgba(p.text_1))
                .grow(1.0),
        )
        .child(text(meta).font(ty::MONO_MICRO).color(rgba(p.text_2)));
    if let Some(cb) = on_toggle {
        r = r
            .role("checkbox")
            .label(title)
            .checked(checked)
            .focusable(true)
            .on_press(cb);
    }
    r
}

/// Horizontal magnetic slider (`transitions.dev` feel): instant 1:1 follow while dragging,
/// active passed detent dots, and spring snap settle on release.
#[allow(clippy::too_many_arguments)]
fn eq_style_h_slider(
    p: Palette,
    key: &'static str,
    title: &str,
    value_label: &str,
    ratio: f32,
    dragging: bool,
    tick_labels: &[&'static str],
    detents: &[f32],
    on_change: impl Fn(&mut State, Phase, f32) + 'static,
) -> El {
    let r = ratio.clamp(0.0, 1.0);
    let mut grid = el().absolute(0.0, 0.0).w_full().h(56.0).a11y_hidden();
    for (&d, &lbl) in detents.iter().zip(tick_labels.iter()) {
        let passed = d <= r + 0.015;
        grid = grid
            .child(
                row()
                    .absolute(0.0, 18.0)
                    .w_full()
                    .h(6.0)
                    .center_y()
                    .child(el().grow(d.max(0.0001)))
                    .child(el().size(6.0, 6.0).radius(3.0).fill(rgba(if passed {
                        p.accent
                    } else {
                        p.line_strong
                    })))
                    .child(el().grow((1.0 - d).max(0.0001))),
            )
            .child(
                row()
                    .absolute(0.0, 36.0)
                    .w_full()
                    .child(el().grow(d.max(0.0001)))
                    .child(
                        text(lbl)
                            .font(ty::MONO_MICRO)
                            .color(rgba(if passed { p.text_2 } else { p.text_3 }))
                            .single_line(),
                    )
                    .child(el().grow((1.0 - d).max(0.0001))),
            );
    }

    let knob_sz = if dragging { 15.0 } else { 12.0 };
    let mut fill_bar = el()
        .grow(r.max(0.0001))
        .h(4.0)
        .radius(2.0)
        .fill(rgba(p.accent));
    let mut knob_row = row()
        .absolute(0.0, 21.0 - knob_sz * 0.5)
        .w_full()
        .h(knob_sz)
        .center_y()
        .a11y_hidden()
        .child(el().grow(r.max(0.0001)))
        .child(
            el().size(knob_sz, knob_sz)
                .radius(knob_sz * 0.5)
                .fill(rgba(if dragging { p.accent } else { p.bg_elevated }))
                .border(2.0, rgba(p.accent))
                .shadow(
                    if dragging { 3.0 } else { 1.0 },
                    if dragging { 10.0 } else { 4.0 },
                    rgba(p.shadow_btn),
                ),
        )
        .child(el().grow((1.0 - r).max(0.0001)));
    // Only spring-settle when NOT dragging so the thumb tracks the cursor 1:1 with zero jerk.
    if !dragging {
        fill_bar = fill_bar.motion(motion::SNAPPY);
        knob_row = knob_row.motion(motion::SNAPPY);
    }

    let bay = el()
        .key(key)
        .role("slider")
        .label(title)
        .w_full()
        .h(56.0)
        .px(16.0)
        .radius(10.0)
        .fill(rgba(p.bg_shell))
        .border(
            0.5,
            rgba(if dragging {
                p.accent.with_alpha(96)
            } else {
                p.line_subtle
            }),
        )
        .child(
            el().w_full()
                .h(56.0)
                .child(grid)
                .child(
                    el().absolute(0.0, 19.0)
                        .w_full()
                        .h(4.0)
                        .radius(2.0)
                        .fill(rgba(p.bg_active))
                        .a11y_hidden(),
                )
                .child(
                    row()
                        .absolute(0.0, 19.0)
                        .w_full()
                        .h(4.0)
                        .a11y_hidden()
                        .child(fill_bar)
                        .child(el().grow((1.0 - r).max(0.0001)).h(4.0)),
                )
                .child(knob_row),
        )
        .on_drag(move |s: &mut State, d: &mut Drag, _tx: &mut Tx| {
            let next = ((d.x - 16.0) / (d.w - 32.0).max(1.0)).clamp(0.0, 1.0);
            on_change(s, d.phase, next);
        });

    col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text(title).font(ty::UI_MEDIUM).color(rgba(p.text_1)))
                .child(text(value_label).font(ty::MONO_DATA).color(rgba(p.accent))),
        )
        .child(bay)
}

/// Modal dialog showing available OTA update release notes, progress, and actions.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MdBlock {
    Gap,
    Rule,
    Heading(String),
    Bullet { indent: usize, text: String },
    Quote(String),
    Paragraph(String),
}

fn strip_inline_md(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // Convert [label](url) to label
        if chars[i] == '['
            && let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let close = i + 1 + close_rel;
            if chars.get(close + 1) == Some(&'(')
                && let Some(end_rel) = chars[close + 2..].iter().position(|&c| c == ')')
            {
                out.extend(&chars[i + 1..close]);
                i = close + 2 + end_rel + 1;
                continue;
            }
        }
        // Strip inline markdown markers (** __ ` *)
        if chars[i] == '*' || chars[i] == '`' {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    // Shorten bare GitHub compare URLs so unbroken links never clip inside narrow update modals.
    if let Some(pos) = out.find("https://github.com/")
        && let Some(cmp) = out[pos..].find("/compare/")
    {
        let start = pos;
        let range_start = pos + cmp + "/compare/".len();
        let range_end = out[range_start..]
            .find(char::is_whitespace)
            .map_or(out.len(), |off| range_start + off);
        let range = out[range_start..range_end].to_owned();
        if !range.is_empty() {
            out.replace_range(start..range_end, &range);
        }
    }
    out
}

fn parse_md_blocks(raw: &str) -> Vec<MdBlock> {
    // Normalize CRLF and escaped literal "\n" sequences from JSON payloads.
    let normalized = raw.replace("\r\n", "\n").replace("\\n", "\n");
    let mut blocks = Vec::new();
    for raw_line in normalized.lines() {
        let leading_spaces = raw_line.chars().take_while(|c| *c == ' ').count();
        let line = raw_line.trim();
        if line.is_empty() {
            blocks.push(MdBlock::Gap);
            continue;
        }
        if line.len() >= 3 && line.chars().all(|c| c == '-' || c == '*' || c == '_') {
            blocks.push(MdBlock::Rule);
            continue;
        }
        if let Some(h) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
            .or_else(|| line.strip_prefix("# "))
        {
            blocks.push(MdBlock::Heading(strip_inline_md(h.trim())));
            continue;
        }
        if let Some(q) = line.strip_prefix("> ") {
            blocks.push(MdBlock::Quote(strip_inline_md(q.trim())));
            continue;
        }
        if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            blocks.push(MdBlock::Bullet {
                indent: (leading_spaces / 2).min(2),
                text: strip_inline_md(item.trim()),
            });
            continue;
        }
        let ordered = line
            .split_once(". ")
            .filter(|(num, _)| !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()));
        if let Some((_, item)) = ordered {
            blocks.push(MdBlock::Bullet {
                indent: (leading_spaces / 2).min(2),
                text: strip_inline_md(item.trim()),
            });
            continue;
        }
        blocks.push(MdBlock::Paragraph(strip_inline_md(line)));
    }
    blocks
}

fn update_modal(s: &State, p: Palette) -> El {
    let Some(ref info) = s.update_info else {
        return el();
    };
    let pct = (s.update_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
    let mut notes = col().w_full().min_w(0.0).gap(6.0);
    let raw_body = info.body.trim();
    if raw_body.is_empty() {
        notes = notes.child(
            text("Список изменений не указан.")
                .font(ty::CAPTION)
                .color(rgba(p.text_2))
                .w_full()
                .min_w(0.0)
                .wrap(),
        );
    } else {
        for block in parse_md_blocks(raw_body) {
            match block {
                MdBlock::Gap => {
                    notes = notes.child(el().h(4.0));
                }
                MdBlock::Rule => {
                    notes = notes.child(el().w_full().h(1.0).my(3.0).fill(rgba(p.line_subtle)));
                }
                MdBlock::Heading(h) => {
                    notes = notes.child(
                        text(h)
                            .font(ty::UI_MEDIUM)
                            .color(rgba(p.text_1))
                            .w_full()
                            .min_w(0.0)
                            .wrap_anywhere(),
                    );
                }
                MdBlock::Quote(q) => {
                    notes = notes.child(
                        row()
                            .w_full()
                            .min_w(0.0)
                            .gap(8.0)
                            .child(el().w(2.0).shrink().fill(rgba(p.accent.with_alpha(150))))
                            .child(
                                text(q)
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .wrap_anywhere(),
                            ),
                    );
                }
                MdBlock::Bullet { indent, text: item } => {
                    notes = notes.child(
                        row()
                            .w_full()
                            .min_w(0.0)
                            .pl(indent as f32 * 14.0)
                            .gap(8.0)
                            .child(
                                el().w(4.0)
                                    .h(4.0)
                                    .mt(7.0)
                                    .radius(2.0)
                                    .shrink()
                                    .fill(rgba(p.accent))
                                    .a11y_hidden(),
                            )
                            .child(
                                text(item)
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_2))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .wrap_anywhere(),
                            ),
                    );
                }
                MdBlock::Paragraph(line) => {
                    notes = notes.child(
                        text(line)
                            .font(ty::CAPTION)
                            .color(rgba(p.text_2))
                            .w_full()
                            .min_w(0.0)
                            .wrap_anywhere(),
                    );
                }
            }
        }
    }
    el().key("update-modal")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(0.58))
        .center()
        .child(
            col()
                .w(520.0)
                .padding(22.0)
                .gap(14.0)
                .radius(radius::CANVAS)
                .fill(rgba(p.bg_elevated))
                .border(0.75, rgba(p.line_strong))
                .shadow(10.0, 32.0, rgba(p.shadow_dock))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            col()
                                .gap(2.0)
                                .child(
                                    text(format!("Доступно обновление v{}", info.version))
                                        .font(ty::SECTION_TITLE)
                                        .color(rgba(p.text_1)),
                                )
                                .child(
                                    text(format!("Текущая версия: v{}", env!("CARGO_PKG_VERSION")))
                                        .font(ty::MONO_MICRO)
                                        .color(rgba(p.text_3)),
                                ),
                        )
                        .child(icon_btn(
                            IconBtn {
                                key: "upd-minimize".into(),
                                label: "Свернуть в сайдбар",
                                glyph: &icons::WIN_MIN,
                                size: 12.0,
                                box_size: 28.0,
                                fg: rgba(p.text_2),
                                hover_bg: rgba(p.text_1.with_alpha(18)),
                            },
                            |s| {
                                s.update_minimized = true;
                                s.update_modal_open = false;
                            },
                        )),
                )
                .child(
                    el().w_full()
                        .min_w(0.0)
                        .h(220.0)
                        .radius(radius::MD)
                        .fill(rgba(p.bg_canvas))
                        .border(0.5, rgba(p.line_subtle))
                        .clip_rounded(radius::MD)
                        .child(
                            col()
                                .key("upd-notes-scroll")
                                .w_full()
                                .h_full()
                                .min_w(0.0)
                                .px(14.0)
                                .py(12.0)
                                .scroll(ScrollSpec {
                                    stick_bottom: false,
                                })
                                .scroll_edge_fade(14.0)
                                .child(notes),
                        ),
                )
                .child(if s.update_downloading {
                    col()
                        .w_full()
                        .gap(6.0)
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .child(
                                    text("Загрузка и проверка SHA-256...")
                                        .font(ty::CAPTION)
                                        .color(rgba(p.text_2)),
                                )
                                .child(
                                    text(format!("{pct}%"))
                                        .font(ty::MONO_MICRO)
                                        .color(rgba(p.accent)),
                                ),
                        )
                        .child(
                            el().w_full()
                                .h(6.0)
                                .radius(3.0)
                                .fill(rgba(p.bg_active))
                                .child(
                                    el().w((476.0 * s.update_progress.clamp(0.0, 1.0)).max(8.0))
                                        .h(6.0)
                                        .radius(3.0)
                                        .fill(rgba(p.accent)),
                                ),
                        )
                } else if let Some(ref note) = s.update_status_note {
                    text(note.clone())
                        .font(ty::CAPTION)
                        .color(rgba(p.text_3))
                        .w_full()
                } else {
                    el()
                })
                .child(
                    row()
                        .w_full()
                        .justify_end()
                        .gap(8.0)
                        .child(pill_btn(p, "upd-later", "Позже", false, 32.0, |s| {
                            s.update_minimized = true;
                            s.update_modal_open = false;
                        }))
                        .child(if s.update_ready_path.is_some() {
                            pill_btn(p, "upd-install", "Установить", true, 32.0, |s| {
                                s.install_ready_update()
                            })
                        } else if s.update_downloading {
                            pill_btn(p, "upd-hide", "Свернуть", false, 32.0, |s| {
                                s.update_minimized = true;
                                s.update_modal_open = false;
                            })
                        } else {
                            pill_btn(p, "upd-download", "Скачать", true, 32.0, |s| {
                                s.start_update_download()
                            })
                        }),
                ),
        )
}

fn create_playlist_modal(s: &State, p: Palette) -> El {
    let mut card = col()
        .w(480.0)
        .padding(22.0)
        .gap(16.0)
        .radius(radius::DOCK)
        .fill(rgba(p.bg_canvas))
        .border(0.75, rgba(p.line_strong))
        .shadow(16.0, 44.0, rgba(p.shadow_dock))
        .on_press(|_: &mut State| {});
    if !s.eco_background && !s.auto_eco {
        card = card.backdrop_blur(22.0);
    }

    el().key("create-pl-modal")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(rgba(p.scrim))
        .center()
        .on_press(|s: &mut State| s.create_pl_open = false)
        .child(
            card.child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        text("Новый плейлист")
                            .font(ty::HERO_TITLE)
                            .color(rgba(p.text_1)),
                    )
                    .child(icon_btn(
                        IconBtn {
                            key: "pl-modal-close".into(),
                            label: "Закрыть",
                            glyph: &icons::CLOSE,
                            size: 14.0,
                            box_size: 28.0,
                            fg: rgba(p.text_3),
                            hover_bg: rgba(p.bg_hover),
                        },
                        |s| s.create_pl_open = false,
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(16.0)
                    .center_y()
                    .child(track_art(0x2B1810, 88.0, radius::XL, None))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(6.0)
                            .child(
                                text("Название")
                                    .font(ty::CAPTION_MEDIUM)
                                    .color(rgba(p.text_2)),
                            )
                            .child(
                                el().w_full()
                                    .h(38.0)
                                    .px(12.0)
                                    .center_y()
                                    .radius(radius::MD)
                                    .fill(rgba(p.bg_elevated))
                                    .border(0.75, rgba(p.accent.with_alpha(120)))
                                    .child(
                                        text_input(&s.pl_title_input, ty::UI)
                                            .key("pl-title-input")
                                            .label("Название плейлиста")
                                            .single_line()
                                            .w_full()
                                            .color(rgba(p.text_1))
                                            .placeholder("Ночные поездки", rgba(p.text_3))
                                            .on_edit(|s: &mut State| &mut s.pl_title_input)
                                            .on_submit(|s: &mut State, _| {
                                                s.submit_create_playlist()
                                            }),
                                    ),
                            ),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("Описание (необязательно)")
                            .font(ty::CAPTION_MEDIUM)
                            .color(rgba(p.text_2)),
                    )
                    .child(
                        el().w_full()
                            .h(42.0)
                            .px(12.0)
                            .center_y()
                            .radius(radius::MD)
                            .fill(rgba(p.bg_elevated))
                            .border(0.5, rgba(p.line_subtle))
                            .child(
                                text_input(&s.pl_desc_input, ty::UI)
                                    .key("pl-desc-input")
                                    .label("Описание плейлиста")
                                    .single_line()
                                    .w_full()
                                    .color(rgba(p.text_1))
                                    .placeholder(
                                        "Спокойная электроника для дороги...",
                                        rgba(p.text_3),
                                    )
                                    .on_edit(|s: &mut State| &mut s.pl_desc_input),
                            ),
                    ),
            )
            .child(
                text("Сохраняется локально в приложении.")
                    .font(ty::CAPTION)
                    .color(rgba(p.text_3)),
            )
            .child(if let Some(ref err) = s.pl_error {
                text(err.clone()).font(ty::CAPTION).color(hex(0xF87171))
            } else {
                el().h(0.0)
            })
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .pt(4.0)
                    .child(pill_btn(p, "pl-cancel", "Отмена", false, 36.0, |s| {
                        s.create_pl_open = false
                    }))
                    .child(pill_btn(
                        p,
                        "pl-submit",
                        "Создать",
                        true,
                        36.0,
                        |s| s.submit_create_playlist(),
                    )),
            ),
        )
}

/// Modal picker to add/remove the selected track inside any locally saved playlist.
fn add_to_playlist_modal(s: &State, p: Palette) -> El {
    let Some(ref target) = s.add_pl_track else {
        return el().h(0.0);
    };
    let target_id = target.id;
    let target_title = target.title.clone();
    let local_pls: Vec<&UiPlaylist> = s
        .playlists
        .iter()
        .filter(|pl| pl.id.is_some_and(|id| id >= LOCAL_PLAYLIST_ID_BASE))
        .collect();

    let mut list = col().w_full().gap(6.0);
    if local_pls.is_empty() {
        list = list.child(
            el().w_full()
                .padding(16.0)
                .radius(radius::LG)
                .fill(rgba(p.bg_elevated))
                .border(0.5, rgba(p.line_subtle))
                .child(
                    text("Локальных плейлистов пока нет. Создайте первый.")
                        .font(ty::CAPTION)
                        .color(rgba(p.text_2)),
                ),
        );
    } else {
        for (i, pl) in local_pls.into_iter().enumerate() {
            let Some(pid) = pl.id else {
                continue;
            };
            let has_track = pl.tracks.iter().any(|t| t.id == target_id);
            list = list.child(
                row()
                    .key(format!("add-pl-opt-{i}"))
                    .role("button")
                    .label(pl.title.clone())
                    .focusable(true)
                    .w_full()
                    .h(48.0)
                    .px(12.0)
                    .gap(12.0)
                    .center_y()
                    .radius(radius::LG)
                    .fill(rgba(if has_track {
                        p.accent_soft
                    } else {
                        p.bg_elevated
                    }))
                    .border(
                        0.5,
                        rgba(if has_track {
                            p.accent.with_alpha(120)
                        } else {
                            p.line_subtle
                        }),
                    )
                    .hover(rgba(p.bg_hover))
                    .on_press(move |s: &mut State| s.toggle_track_in_playlist(pid))
                    .child(track_art(
                        pl.color_hex,
                        32.0,
                        radius::MD,
                        s.artwork_for(pl.artwork_url.as_deref()),
                    ))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(pl.title.clone())
                                    .font(ty::UI_MEDIUM)
                                    .color(rgba(p.text_1))
                                    .single_line()
                                    .truncate_fade(),
                            )
                            .child(
                                text(format!("{} треков", pl.track_count))
                                    .font(ty::MONO_MICRO)
                                    .color(rgba(p.text_3)),
                            ),
                    )
                    .child(
                        icon(
                            if has_track {
                                &icons::CHECK
                            } else {
                                &icons::PLUS
                            },
                            14.0,
                        )
                        .color(rgba(if has_track { p.accent } else { p.text_3 }))
                        .a11y_hidden(),
                    ),
            );
        }
    }

    let mut card = col()
        .w(420.0)
        .padding(20.0)
        .gap(14.0)
        .radius(radius::DOCK)
        .fill(rgba(p.bg_canvas))
        .border(0.75, rgba(p.line_strong))
        .shadow(16.0, 44.0, rgba(p.shadow_dock))
        .on_press(|_: &mut State| {});
    if !s.eco_background && !s.auto_eco {
        card = card.backdrop_blur(22.0);
    }

    el().key("add-pl-modal")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(rgba(p.scrim))
        .center()
        .on_press(|s: &mut State| s.add_pl_track = None)
        .child(
            card.child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text("Добавить в плейлист")
                                    .font(ty::HERO_TITLE)
                                    .color(rgba(p.text_1)),
                            )
                            .child(
                                text(target_title)
                                    .font(ty::CAPTION)
                                    .color(rgba(p.text_3))
                                    .single_line()
                                    .truncate_fade(),
                            ),
                    )
                    .child(icon_btn(
                        IconBtn {
                            key: "add-pl-close".into(),
                            label: "Закрыть",
                            glyph: &icons::CLOSE,
                            size: 14.0,
                            box_size: 28.0,
                            fg: rgba(p.text_3),
                            hover_bg: rgba(p.bg_hover),
                        },
                        |s| s.add_pl_track = None,
                    )),
            )
            .child(list)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .pt(2.0)
                    .child(pill_btn(
                        p,
                        "add-pl-new",
                        "Новый плейлист",
                        false,
                        34.0,
                        |s| {
                            s.add_pl_track = None;
                            s.open_create_playlist();
                        },
                    ))
                    .child(pill_btn(
                        p,
                        "add-pl-done",
                        "Готово",
                        true,
                        34.0,
                        |s| s.add_pl_track = None,
                    )),
            ),
        )
}

/// Renders one lyric line with word-by-word karaoke coloring (spoken white, current accent, upcoming muted).
/// Pure typography with zero drop-shadow boxes; wraps long lines cleanly inside container width.
pub(crate) fn karaoke_word_row(
    p: Palette,
    line: &LyricLine,
    word_idx: usize,
    font: rune::TextStyle,
    gap: f32,
    underline_active: bool,
) -> El {
    let mut r = row().w_full().min_w(0.0).gap(gap).center_y().flex_wrap();
    if line.words.is_empty() {
        return r.child(text(line.text.clone()).font(font).color(rgba(p.text_1)));
    }
    for (wi, w) in line.words.iter().enumerate() {
        // Identical container structure for every word prevents white ghost text / layout jump on change.
        let (color, bg) = if wi < word_idx {
            (rgba(p.text_1), Color::TRANSPARENT)
        } else if wi == word_idx {
            (
                rgba(p.accent),
                if underline_active {
                    rgba(p.accent.with_alpha(32))
                } else {
                    Color::TRANSPARENT
                },
            )
        } else {
            (rgba(p.text_1.with_alpha(92)), Color::TRANSPARENT)
        };
        r = r.child(
            el().key(format!("kw-{wi}"))
                .px(if underline_active { 3.0 } else { 0.0 })
                .py(1.0)
                .radius(5.0)
                .fill(bg)
                .child(text(w.text.clone()).font(font).color(color)),
        );
    }
    r
}

fn mini_karaoke_panel(s: &State, p: Palette) -> El {
    let tr = s.current_track();
    let dur_ms = tr.duration_sec.max(1).saturating_mul(1000) as f32;

    match &s.lyrics {
        LyricsStatus::Idle | LyricsStatus::Loading => col()
            .key("mini-karaoke-loading")
            .grow(1.0)
            .min_w(0.0)
            .h(188.0)
            .justify_center()
            .gap(12.0)
            .child(
                el().w(240.0)
                    .h(12.0)
                    .radius(4.0)
                    .fill(rgba(p.text_1.with_alpha(18))),
            )
            .child(
                el().w(310.0)
                    .h(15.0)
                    .radius(4.0)
                    .fill(rgba(p.text_1.with_alpha(30))),
            )
            .child(
                el().w(260.0)
                    .h(12.0)
                    .radius(4.0)
                    .fill(rgba(p.text_1.with_alpha(18))),
            ),
        LyricsStatus::NotFound | LyricsStatus::NoModel => {
            let is_no_model = matches!(s.lyrics, LyricsStatus::NoModel);
            let title = if s.whisper_downloading {
                format!(
                    "{}% · Загрузка whisper.cpp",
                    (s.whisper_dl_progress.clamp(0.0, 1.0) * 100.0).round() as u32
                )
            } else if is_no_model {
                "Нет модели whisper.cpp".to_owned()
            } else {
                "Текст не найден".to_owned()
            };
            let btn_label = if is_no_model {
                "Скачать модель"
            } else {
                "Распознать"
            };
            col()
                .key("mini-karaoke-empty")
                .grow(1.0)
                .min_w(0.0)
                .h(188.0)
                .center()
                .gap(14.0)
                .child(text(title).font(ty::BODY_MEDIUM).color(rgba(p.text_1)))
                .child(if s.whisper_downloading {
                    el().w(180.0)
                        .h(4.0)
                        .radius(2.0)
                        .fill(rgba(p.text_1.with_alpha(30)))
                        .child(
                            el().w((180.0 * s.whisper_dl_progress.clamp(0.0, 1.0)).max(6.0))
                                .h(4.0)
                                .radius(2.0)
                                .fill(rgba(p.accent)),
                        )
                } else {
                    let default_m = if s.asr_engine_gigaam {
                        3
                    } else {
                        s.whisper_model.min(2)
                    };
                    let eff_m = s.lyrics_run_model.unwrap_or(default_m);
                    let eff_l = s.lyrics_run_lang.unwrap_or(s.whisper_lang);
                    let m_name = match eff_m {
                        1 => "Small",
                        2 => "Turbo",
                        3 => "GigaAM",
                        _ => "Base",
                    };
                    let l_name = match eff_l {
                        1 => "RU",
                        2 => "EN",
                        _ => "Auto",
                    };
                    let mut picker_col =
                        col().w_full().min_w(0.0).center().gap(8.0).child(
                            row()
                                .w_full()
                                .min_w(0.0)
                                .gap(8.0)
                                .center()
                                .flex_wrap()
                                .child(
                                    row()
                                        .key("lyrics-transcribe-btn")
                                        .role("button")
                                        .label(btn_label)
                                        .focusable(true)
                                        .h(34.0)
                                        .px(18.0)
                                        .gap(7.0)
                                        .center_y()
                                        .radius(17.0)
                                        .fill(rgba(p.accent))
                                        .on_press(move |s: &mut State| {
                                            if is_no_model {
                                                if eff_m == 3 {
                                                    s.send_cmd(BackendCmd::DownloadGigaAm);
                                                } else {
                                                    let model = match eff_m {
                                                        1 => crate::backend::WhisperModel::Small,
                                                        2 => crate::backend::WhisperModel::Turbo,
                                                        _ => crate::backend::WhisperModel::Base,
                                                    };
                                                    s.send_cmd(BackendCmd::DownloadWhisper(model));
                                                }
                                            } else {
                                                s.start_transcribe();
                                            }
                                        })
                                        .child(
                                            icon(
                                                if is_no_model {
                                                    &icons::DOWNLOAD
                                                } else {
                                                    &icons::SPARK
                                                },
                                                14.0,
                                            )
                                            .color(rgba(p.accent_ink))
                                            .a11y_hidden(),
                                        )
                                        .child(
                                            text(btn_label)
                                                .font(ty::UI_SEMIBOLD)
                                                .color(rgba(p.accent_ink)),
                                        ),
                                )
                                .child(
                                    row()
                                        .key("lyrics-run-opts-btn")
                                        .role("button")
                                        .label("Выбрать модель и язык для этого запуска")
                                        .focusable(true)
                                        .h(34.0)
                                        .px(11.0)
                                        .gap(5.0)
                                        .center_y()
                                        .radius(17.0)
                                        .fill(rgba(p.text_1.with_alpha(
                                            if s.lyrics_run_menu_open { 28 } else { 16 },
                                        )))
                                        .border(0.5, rgba(p.line_strong))
                                        .hover(rgba(p.text_1.with_alpha(26)))
                                        .on_press(|s: &mut State| {
                                            s.lyrics_run_menu_open = !s.lyrics_run_menu_open;
                                        })
                                        .child(
                                            text(format!("{m_name} · {l_name}"))
                                                .font(ty::CAPTION_MEDIUM)
                                                .color(rgba(p.text_1)),
                                        )
                                        .child(
                                            icon(&icons::CHEVRON_DOWN, 12.0)
                                                .color(rgba(p.text_2))
                                                .a11y_hidden(),
                                        ),
                                ),
                        );
                    if s.lyrics_run_menu_open {
                        let sel_installed = if eff_m == 3 {
                            s.gigaam_installed
                        } else {
                            s.whisper_installed
                        };
                        let sel_downloading = if eff_m == 3 {
                            s.gigaam_downloading
                        } else {
                            s.whisper_downloading
                        };
                        let sel_pct = if eff_m == 3 {
                            (s.gigaam_dl_progress.clamp(0.0, 1.0) * 100.0).round() as u32
                        } else {
                            (s.whisper_dl_progress.clamp(0.0, 1.0) * 100.0).round() as u32
                        };
                        let (st_label, st_col, st_bg) = if sel_downloading {
                            (
                                format!("Загрузка {sel_pct}%"),
                                rgba(p.accent),
                                rgba(p.accent_soft),
                            )
                        } else if sel_installed {
                            (
                                "Готова".to_owned(),
                                rgba(p.status_ok),
                                rgba(p.status_ok.with_alpha(30)),
                            )
                        } else {
                            ("Не скачана".to_owned(), rgba(p.text_3), rgba(p.bg_canvas))
                        };
                        picker_col = picker_col.child(
                            col()
                                .key("lyrics-run-opts-menu")
                                .w(276.0)
                                .gap(8.0)
                                .px(10.0)
                                .py(10.0)
                                .radius(radius::MD)
                                .fill(rgba(p.bg_elevated))
                                .border(0.5, rgba(p.line_strong))
                                .shadow(6.0, 18.0, rgba(p.shadow_dock))
                                .child(
                                    row()
                                        .w_full()
                                        .justify_between()
                                        .center_y()
                                        .child(
                                            text("Движок и модель")
                                                .font(ty::MICRO)
                                                .color(rgba(p.text_2)),
                                        )
                                        .child(
                                            el().px(7.0)
                                                .py(2.0)
                                                .radius(radius::SM)
                                                .fill(st_bg)
                                                .child(
                                                    text(st_label)
                                                        .font(ty::MONO_MICRO)
                                                        .color(st_col),
                                                ),
                                        ),
                                )
                                .child(segmented(
                                    p,
                                    "lyrics-run-model",
                                    &["Base", "Small", "Turbo", "GigaAM"],
                                    eff_m as usize,
                                    60.0,
                                    |s, i| s.lyrics_run_model = Some(i.min(3) as u8),
                                ))
                                .child(if eff_m == 3 {
                                    text("GigaAM лучше распознаёт русский рэп и быструю речь.")
                                        .font(ty::MICRO)
                                        .color(rgba(p.text_3))
                                        .w_full()
                                        .wrap()
                                } else {
                                    row()
                                        .w_full()
                                        .justify_between()
                                        .center_y()
                                        .child(text("Язык").font(ty::MICRO).color(rgba(p.text_2)))
                                        .child(segmented(
                                            p,
                                            "lyrics-run-lang",
                                            &["Auto", "RU", "EN"],
                                            eff_l as usize,
                                            56.0,
                                            |s, i| s.lyrics_run_lang = Some(i.min(2) as u8),
                                        ))
                                }),
                        );
                    }
                    picker_col
                })
        }
        LyricsStatus::Transcribing { progress, lines } => {
            let pct = (progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            let mut body = col()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .grow(1.0)
                .justify_center()
                .clip_y();
            let start = lines.len().saturating_sub(3);
            for (offset, line) in lines[start..].iter().enumerate() {
                let idx = start + offset;
                let is_last = idx + 1 == lines.len();
                if is_last {
                    body = body.child(karaoke_word_row(
                        p,
                        line,
                        line.words.len().saturating_sub(1),
                        ty::LYRIC_ACTIVE,
                        5.0,
                        false,
                    ));
                } else {
                    let alpha = if offset == 0 && lines.len() >= 3 {
                        78
                    } else {
                        126
                    };
                    body = body.child(
                        text(line.text.clone())
                            .font(ty::BODY_MEDIUM)
                            .color(rgba(p.text_1.with_alpha(alpha)))
                            .single_line()
                            .truncate_fade(),
                    );
                }
            }
            body = body.child(
                el().w(180.0)
                    .h(10.0)
                    .radius(4.0)
                    .fill(rgba(p.text_1.with_alpha(22))),
            );
            col()
                .key("mini-karaoke-transcribing")
                .grow(1.0)
                .min_w(260.0)
                .h(188.0)
                .gap(10.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(
                            row()
                                .grow(1.0)
                                .min_w(80.0)
                                .h(2.5)
                                .radius(1.5)
                                .fill(rgba(p.text_1.with_alpha(30)))
                                .clip_rounded(1.5)
                                .child(
                                    el().grow(progress.clamp(0.0, 1.0).max(0.0001))
                                        .h(2.5)
                                        .radius(1.5)
                                        .fill(rgba(p.accent)),
                                )
                                .child(
                                    el().grow((1.0 - progress.clamp(0.0, 1.0)).max(0.0001))
                                        .h(2.5),
                                ),
                        )
                        .child(
                            text(format!("{pct}%"))
                                .font(ty::MONO_MICRO)
                                .color(rgba(p.text_3)),
                        )
                        .child(
                            el().key("lyrics-cancel-btn")
                                .role("button")
                                .label("Отмена")
                                .focusable(true)
                                .px(10.0)
                                .py(4.0)
                                .radius(radius::SM)
                                .fill(rgba(p.text_1.with_alpha(16)))
                                .border(0.5, rgba(p.line_subtle))
                                .on_press(|s: &mut State| s.cancel_transcribe())
                                .child(text("Отмена").font(ty::MICRO).color(rgba(p.text_2))),
                        ),
                )
                .child(body)
        }
        LyricsStatus::Ready(doc) => {
            let active_l = s
                .active_lyric_line
                .unwrap_or(0)
                .min(doc.lines.len().saturating_sub(1));
            let active_w = s.active_lyric_word.unwrap_or(0);
            let win_start = active_l.saturating_sub(2);
            let win_end = (win_start + 5).min(doc.lines.len());

            let mut list = col()
                .w_full()
                .min_w(0.0)
                .pr(12.0)
                .grow(1.0)
                .justify_center()
                .gap(7.0)
                .clip_rounded(0.0);
            for (i, line) in doc.lines[win_start..win_end].iter().enumerate() {
                let idx = win_start + i;
                let ratio = (line.start_ms as f32 / dur_ms).clamp(0.0, 1.0);
                let is_active = idx == active_l && doc.synced;
                let dist = idx.abs_diff(active_l);
                let item = if is_active {
                    karaoke_word_row(p, line, active_w, ty::LYRIC_ACTIVE, 5.0, false)
                } else {
                    let alpha = if !doc.synced {
                        205
                    } else if dist == 1 {
                        112
                    } else {
                        66
                    };
                    text(line.text.clone())
                        .font(ty::BODY_MEDIUM)
                        .color(rgba(p.text_1.with_alpha(alpha)))
                        .single_line()
                        .truncate_fade()
                };
                let mut clickable = el()
                    .key(format!("mini-lyr-{idx}"))
                    .w_full()
                    .min_w(0.0)
                    .motion(motion::SETTLE)
                    .scale(if is_active { 1.0 } else { 0.98 })
                    .role("button")
                    .label(line.text.clone())
                    .focusable(true)
                    .child(item);
                if doc.synced {
                    clickable = clickable.on_press(move |s: &mut State| s.seek_to(ratio));
                }
                list = list.child(clickable);
            }

            row()
                .key("mini-karaoke-ready")
                .grow(1.0)
                .min_w(260.0)
                .h(188.0)
                .center_y()
                .child(list)
                .child(
                    col()
                        .h_full()
                        .justify_start()
                        .gap(6.0)
                        .child(
                            el().key("karaoke-expand-btn")
                                .role("button")
                                .label("Открыть караоке")
                                .focusable(true)
                                .size(26.0, 26.0)
                                .radius(radius::SM)
                                .fill(rgba(p.text_1.with_alpha(16)))
                                .border(0.5, rgba(p.line_subtle))
                                .center()
                                .on_press(|s: &mut State| s.karaoke_open = true)
                                .child(
                                    icon(&icons::EXPAND, 13.0)
                                        .color(rgba(p.text_1))
                                        .a11y_hidden(),
                                ),
                        )
                        .child(if !doc.synced {
                            row()
                                .key("mini-karaoke-autotime-btn")
                                .role("button")
                                .label("Разметить тайминги")
                                .focusable(true)
                                .h(26.0)
                                .px(8.0)
                                .gap(4.0)
                                .center_y()
                                .radius(radius::SM)
                                .fill(rgba(p.text_1.with_alpha(16)))
                                .border(0.5, rgba(p.line_subtle))
                                .hover(rgba(p.bg_hover))
                                .on_press(|s: &mut State| s.auto_time_current_lyrics())
                                .child(
                                    icon(&icons::SPARK, 11.0)
                                        .color(rgba(p.accent))
                                        .a11y_hidden(),
                                )
                                .child(text("Разметить").font(ty::MICRO).color(rgba(p.text_1)))
                        } else {
                            el()
                        }),
                )
        }
    }
}

/// Fullscreen Karaoke overlay (`C4`) keeping the exact RustCloud chrome & floating Player Dock.
fn karaoke_overlay(s: &State, p: Palette) -> El {
    let tr = s.current_track();
    let dur_ms = tr.duration_sec.max(1).saturating_mul(1000) as f32;
    let pulse = if s.playing && !s.auto_eco {
        (0.76 + s.bass_energy * 0.56).clamp(0.72, 1.32)
    } else {
        0.78
    };

    let top = row()
        .w_full()
        .px(32.0)
        .pt(22.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(track_art(
                    tr.art_hex,
                    42.0,
                    radius::MD,
                    s.artwork_for(tr.artwork_url.as_deref()),
                ))
                .child(
                    col()
                        .gap(1.0)
                        .child(
                            text(tr.title.clone())
                                .font(ty::BODY_MEDIUM)
                                .color(rgba(p.text_1))
                                .single_line()
                                .truncate_fade(),
                        )
                        .child(
                            text(tr.artist.clone())
                                .font(ty::CAPTION)
                                .color(rgba(p.text_2))
                                .single_line()
                                .truncate_fade(),
                        ),
                ),
        )
        .child({
            let mut right = row().gap(8.0).center_y();
            if let LyricsStatus::Ready(doc) = &s.lyrics {
                if !doc.synced {
                    right = right.child(
                        row()
                            .key("karaoke-autotime-btn")
                            .role("button")
                            .label("Разметить тайминги")
                            .focusable(true)
                            .h(34.0)
                            .px(12.0)
                            .gap(6.0)
                            .center_y()
                            .radius(radius::MD)
                            .fill(rgba(p.text_1.with_alpha(16)))
                            .border(0.5, rgba(p.line_strong))
                            .hover(rgba(p.bg_hover))
                            .on_press(|s: &mut State| s.auto_time_current_lyrics())
                            .child(
                                icon(&icons::SPARK, 13.0)
                                    .color(rgba(p.accent))
                                    .a11y_hidden(),
                            )
                            .child(
                                text("Разметить")
                                    .font(ty::CAPTION_MEDIUM)
                                    .color(rgba(p.text_1)),
                            ),
                    );
                }
                right = right.child(
                    row()
                        .key("karaoke-import-lrc")
                        .role("button")
                        .label("Импортировать .lrc")
                        .focusable(true)
                        .h(34.0)
                        .px(11.0)
                        .gap(6.0)
                        .center_y()
                        .radius(radius::MD)
                        .fill(rgba(p.text_1.with_alpha(16)))
                        .border(0.5, rgba(p.line_strong))
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| s.import_current_lyrics())
                        .child(
                            icon(&icons::DOWNLOAD, 13.0)
                                .color(rgba(p.text_1))
                                .a11y_hidden(),
                        )
                        .child(
                            text("Импорт")
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(p.text_1)),
                        ),
                );
                right = right.child(
                    row()
                        .key("karaoke-export-lrc")
                        .role("button")
                        .label("Экспортировать .lrc")
                        .focusable(true)
                        .h(34.0)
                        .px(11.0)
                        .gap(6.0)
                        .center_y()
                        .radius(radius::MD)
                        .fill(rgba(p.text_1.with_alpha(16)))
                        .border(0.5, rgba(p.line_strong))
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| s.export_current_lyrics())
                        .child(
                            icon(&icons::UPLOAD, 13.0)
                                .color(rgba(p.text_1))
                                .a11y_hidden(),
                        )
                        .child(
                            text("Экспорт")
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(p.text_1)),
                        ),
                );
            } else {
                right = right.child(
                    row()
                        .key("karaoke-import-lrc")
                        .role("button")
                        .label("Импортировать .lrc")
                        .focusable(true)
                        .h(34.0)
                        .px(11.0)
                        .gap(6.0)
                        .center_y()
                        .radius(radius::MD)
                        .fill(rgba(p.text_1.with_alpha(16)))
                        .border(0.5, rgba(p.line_strong))
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| s.import_current_lyrics())
                        .child(
                            icon(&icons::DOWNLOAD, 13.0)
                                .color(rgba(p.text_1))
                                .a11y_hidden(),
                        )
                        .child(
                            text("Импорт")
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(p.text_1)),
                        ),
                );
                right = right.child(
                    row()
                        .key("karaoke-create-lrc")
                        .role("button")
                        .label("Создать LRC вручную")
                        .focusable(true)
                        .h(34.0)
                        .px(12.0)
                        .gap(6.0)
                        .center_y()
                        .radius(radius::MD)
                        .fill(rgba(p.text_1.with_alpha(16)))
                        .border(0.5, rgba(p.line_strong))
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| s.start_manual_lrc())
                        .child(icon(&icons::PLUS, 13.0).color(rgba(p.text_1)).a11y_hidden())
                        .child(
                            text("Создать LRC")
                                .font(ty::CAPTION_MEDIUM)
                                .color(rgba(p.text_1)),
                        ),
                );
            }
            if matches!(s.lyrics, LyricsStatus::Ready(_)) {
                right = right.child(
                    row()
                        .key("karaoke-edit-btn")
                        .role("button")
                        .label(if s.lyrics_editing {
                            "Готово"
                        } else {
                            "Редактировать текст"
                        })
                        .focusable(true)
                        .h(34.0)
                        .px(12.0)
                        .gap(6.0)
                        .center_y()
                        .radius(radius::MD)
                        .fill(rgba(if s.lyrics_editing {
                            p.accent_soft
                        } else {
                            p.text_1.with_alpha(16)
                        }))
                        .border(
                            0.5,
                            rgba(if s.lyrics_editing {
                                p.accent
                            } else {
                                p.line_strong
                            }),
                        )
                        .hover(rgba(p.bg_hover))
                        .on_press(|s: &mut State| s.toggle_lyrics_editing())
                        .child(
                            icon(
                                if s.lyrics_editing {
                                    &icons::CHECK
                                } else {
                                    &icons::EDIT
                                },
                                13.0,
                            )
                            .color(rgba(if s.lyrics_editing { p.accent } else { p.text_1 }))
                            .a11y_hidden(),
                        )
                        .child(
                            text(if s.lyrics_editing {
                                "Готово"
                            } else {
                                "Править"
                            })
                            .font(ty::CAPTION_MEDIUM)
                            .color(rgba(if s.lyrics_editing { p.accent } else { p.text_1 })),
                        ),
                );
            }
            right.child(
                row()
                    .key("karaoke-close-btn")
                    .role("button")
                    .label("Свернуть караоке")
                    .focusable(true)
                    .h(34.0)
                    .px(14.0)
                    .gap(8.0)
                    .center_y()
                    .radius(radius::MD)
                    .fill(rgba(p.text_1.with_alpha(16)))
                    .border(0.5, rgba(p.line_strong))
                    .hover(rgba(p.bg_hover))
                    .on_press(|s: &mut State| {
                        s.lyrics_editing = false;
                        s.lyrics_edit_idx = None;
                        s.karaoke_open = false;
                    })
                    .child(
                        icon(&icons::COLLAPSE, 14.0)
                            .color(rgba(p.text_1))
                            .a11y_hidden(),
                    )
                    .child(
                        text("Свернуть")
                            .font(ty::CAPTION_MEDIUM)
                            .color(rgba(p.text_1)),
                    )
                    .child(text("Esc").font(ty::MONO_MICRO).color(rgba(p.text_3))),
            )
        });

    let lyrics_col = match &s.lyrics {
        LyricsStatus::Ready(doc) if s.lyrics_editing => {
            let mut list = col().w_full().min_w(0.0).gap(6.0).py(6.0).child(
                row()
                    .w_full()
                    .gap(8.0)
                    .pb(6.0)
                    .center_y()
                    .child(
                        row()
                            .key("lyr-add-now")
                            .role("button")
                            .label("Добавить строку на текущем времени")
                            .focusable(true)
                            .h(30.0)
                            .px(12.0)
                            .gap(6.0)
                            .center_y()
                            .radius(radius::MD)
                            .fill(rgba(p.accent_soft))
                            .border(0.5, rgba(p.accent))
                            .on_press(|s: &mut State| s.add_lyric_line_now())
                            .child(icon(&icons::PLUS, 12.0).color(rgba(p.accent)).a11y_hidden())
                            .child(
                                text("Строка на текущем времени")
                                    .font(ty::CAPTION_MEDIUM)
                                    .color(rgba(p.accent)),
                            ),
                    )
                    .child(icon_btn(
                        IconBtn {
                            key: "lyr-undo".to_owned(),
                            label: "Назад (Ctrl+Z)",
                            glyph: &icons::UNDO,
                            size: 13.0,
                            box_size: 28.0,
                            fg: rgba(if s.lyrics_undo_stack.is_empty() {
                                p.text_3
                            } else {
                                p.text_1
                            }),
                            hover_bg: rgba(p.bg_hover),
                        },
                        |s| s.undo_lyrics_edit(),
                    ))
                    .child(icon_btn(
                        IconBtn {
                            key: "lyr-redo".to_owned(),
                            label: "Вперёд (Ctrl+Y)",
                            glyph: &icons::REDO,
                            size: 13.0,
                            box_size: 28.0,
                            fg: rgba(if s.lyrics_redo_stack.is_empty() {
                                p.text_3
                            } else {
                                p.text_1
                            }),
                            hover_bg: rgba(p.bg_hover),
                        },
                        |s| s.redo_lyrics_edit(),
                    ))
                    .child(pill_btn(
                        p,
                        "lyr-cancel-all",
                        "Отменить",
                        false,
                        28.0,
                        |s| s.cancel_lyrics_editing(),
                    ))
                    .child(pill_btn(
                        p,
                        "lyr-reset-lrclib",
                        "Сбросить к lrclib.net",
                        false,
                        28.0,
                        |s| s.reset_lyrics_to_lrclib(),
                    ))
                    .child(pill_btn(
                        p,
                        "lyr-share-community",
                        "В базу LRC",
                        false,
                        28.0,
                        |s| s.share_current_lrc(),
                    ))
                    .child(
                        row()
                            .key("lyr-delete-cache")
                            .role("button")
                            .label("Удалить запись .lrc")
                            .focusable(true)
                            .h(28.0)
                            .px(10.0)
                            .gap(5.0)
                            .center_y()
                            .radius(radius::MD)
                            .fill(rgba(p.bg_elevated))
                            .border(0.5, hex_alpha(0xEF4444, 110))
                            .hover(hex_alpha(0xEF4444, 28))
                            .on_press(|s: &mut State| s.delete_current_lyrics_cache())
                            .child(icon(&icons::TRASH, 12.0).color(hex(0xEF4444)).a11y_hidden())
                            .child(
                                text("Удалить запись")
                                    .font(ty::CAPTION_MEDIUM)
                                    .color(hex(0xEF4444)),
                            ),
                    )
                    .child(
                        text(format!("{} стр.", doc.lines.len()))
                            .font(ty::MONO_MICRO)
                            .color(rgba(p.text_3)),
                    ),
            );
            for (idx, line) in doc.lines.iter().enumerate() {
                let ts = if doc.synced {
                    format_duration(line.start_ms / 1000)
                } else {
                    format!("{:02}", idx + 1)
                };
                if s.lyrics_edit_idx == Some(idx) {
                    list = list.child(
                        row()
                            .key(format!("lyr-edit-row-{idx}"))
                            .w_full()
                            .min_w(0.0)
                            .gap(8.0)
                            .center_y()
                            .px(10.0)
                            .py(6.0)
                            .radius(radius::MD)
                            .fill(rgba(p.bg_elevated))
                            .border(0.75, rgba(p.accent))
                            .child(
                                el().w(74.0)
                                    .px(6.0)
                                    .py(3.0)
                                    .radius(4.0)
                                    .fill(rgba(p.bg_canvas))
                                    .border(0.5, rgba(p.line_subtle))
                                    .child(
                                        text_input(&s.lyrics_edit_time_input, ty::MONO_MICRO)
                                            .key(format!("lyr-edit-ts-{idx}"))
                                            .label("Таймкод MM:SS.cc")
                                            .single_line()
                                            .w_full()
                                            .color(rgba(p.accent))
                                            .on_edit(|s: &mut State| &mut s.lyrics_edit_time_input),
                                    ),
                            )
                            .child(
                                text_input(&s.lyrics_edit_input, ty::BODY_MEDIUM)
                                    .key(format!("lyr-edit-input-{idx}"))
                                    .label("Строка текста")
                                    .single_line()
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .color(rgba(p.text_1))
                                    .on_edit(|s: &mut State| &mut s.lyrics_edit_input),
                            )
                            .child(icon_btn(
                                IconBtn {
                                    key: format!("lyr-edit-save-{idx}"),
                                    label: "Сохранить строку",
                                    glyph: &icons::CHECK,
                                    size: 13.0,
                                    box_size: 26.0,
                                    fg: rgba(p.accent),
                                    hover_bg: rgba(p.accent_soft),
                                },
                                |s| s.commit_edit_lyric_line(),
                            ))
                            .child(icon_btn(
                                IconBtn {
                                    key: format!("lyr-edit-cancel-{idx}"),
                                    label: "Отменить правку",
                                    glyph: &icons::CLOSE,
                                    size: 13.0,
                                    box_size: 26.0,
                                    fg: rgba(p.text_2),
                                    hover_bg: rgba(p.bg_hover),
                                },
                                |s| s.cancel_edit_lyric_line(),
                            )),
                    );
                } else {
                    list = list.child(
                        row()
                            .key(format!("lyr-edit-item-{idx}"))
                            .role("button")
                            .label(format!("Изменить строку: {}", line.text))
                            .focusable(true)
                            .w_full()
                            .min_w(0.0)
                            .gap(10.0)
                            .center_y()
                            .px(10.0)
                            .py(7.0)
                            .radius(radius::MD)
                            .hover(rgba(p.bg_hover))
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                s.start_edit_lyric_line(idx);
                                tx.focus_when_shown(format!("lyr-edit-input-{idx}"), false);
                            })
                            .child(
                                el().key(format!("lyr-nudge-m-{idx}"))
                                    .role("button")
                                    .label("Сдвинуть раньше на 0.5 с")
                                    .focusable(true)
                                    .size(22.0, 22.0)
                                    .radius(4.0)
                                    .center()
                                    .hover(rgba(p.bg_hover))
                                    .on_press(move |s: &mut State| s.nudge_lyric_line(idx, -500))
                                    .child(
                                        icon(&icons::BACK, 11.0)
                                            .color(rgba(p.text_3))
                                            .a11y_hidden(),
                                    ),
                            )
                            .child(
                                el().key(format!("lyr-stamp-{idx}"))
                                    .role("button")
                                    .label("Поставить текущее время")
                                    .focusable(true)
                                    .min_w(46.0)
                                    .h(22.0)
                                    .px(6.0)
                                    .radius(4.0)
                                    .center()
                                    .hover(rgba(p.accent_soft))
                                    .on_press(move |s: &mut State| s.stamp_lyric_line_now(idx))
                                    .child(text(ts).font(ty::MONO_MICRO).color(rgba(p.text_3))),
                            )
                            .child(
                                el().key(format!("lyr-nudge-p-{idx}"))
                                    .role("button")
                                    .label("Сдвинуть позже на 0.5 с")
                                    .focusable(true)
                                    .size(22.0, 22.0)
                                    .radius(4.0)
                                    .center()
                                    .hover(rgba(p.bg_hover))
                                    .on_press(move |s: &mut State| s.nudge_lyric_line(idx, 500))
                                    .child(
                                        icon(&icons::FORWARD, 11.0)
                                            .color(rgba(p.text_3))
                                            .a11y_hidden(),
                                    ),
                            )
                            .child(
                                text(line.text.clone())
                                    .font(ty::BODY_MEDIUM)
                                    .color(rgba(p.text_1))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .single_line()
                                    .truncate_fade(),
                            )
                            .child(icon_btn(
                                IconBtn {
                                    key: format!("lyr-split-{idx}"),
                                    label: "Разделить строку",
                                    glyph: &icons::SPLIT,
                                    size: 12.0,
                                    box_size: 24.0,
                                    fg: rgba(p.text_3),
                                    hover_bg: rgba(p.bg_hover),
                                },
                                move |s| s.split_lyric_line(idx),
                            ))
                            .child(icon_btn(
                                IconBtn {
                                    key: format!("lyr-del-{idx}"),
                                    label: "Удалить строку",
                                    glyph: &icons::TRASH,
                                    size: 12.0,
                                    box_size: 24.0,
                                    fg: rgba(p.text_3),
                                    hover_bg: rgba(p.bg_hover),
                                },
                                move |s| s.delete_lyric_line(idx),
                            )),
                    );
                }
            }
            col()
                .key("lyrics-edit-scroll")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .clip_fade(0.0, 0.0, 0.0, 28.0)
                .pb(28.0)
                .gap(6.0)
                .child(list)
        }
        LyricsStatus::Ready(doc) => {
            let active_l = s
                .active_lyric_line
                .unwrap_or(0)
                .min(doc.lines.len().saturating_sub(1));
            let active_w = s.active_lyric_word.unwrap_or(0);
            let win_start = active_l.saturating_sub(2);
            let win_end = (win_start + 6).min(doc.lines.len());
            let mut stack = col()
                .grow(1.0)
                .min_w(0.0)
                .justify_center()
                .gap(20.0)
                .clip_rounded(0.0);
            for (i, line) in doc.lines[win_start..win_end].iter().enumerate() {
                let idx = win_start + i;
                let ratio = (line.start_ms as f32 / dur_ms).clamp(0.0, 1.0);
                let is_active = idx == active_l && doc.synced;
                let dist = idx.abs_diff(active_l);
                let node = if is_active {
                    karaoke_word_row(p, line, active_w, ty::KARAOKE_ACTIVE, 10.0, true)
                } else {
                    let alpha = match dist {
                        1 => 122,
                        2 => 72,
                        _ => 42,
                    };
                    text(line.text.clone())
                        .font(ty::KARAOKE_IDLE)
                        .color(rgba(p.text_1.with_alpha(alpha)))
                        .w_full()
                        .min_w(0.0)
                };
                let mut clickable = el()
                    .key(format!("k-full-{idx}"))
                    .w_full()
                    .min_w(0.0)
                    .motion(motion::SETTLE)
                    .scale(if is_active { 1.0 } else { 0.97 })
                    .role("button")
                    .label(line.text.clone())
                    .focusable(true)
                    .child(node);
                if doc.synced {
                    clickable = clickable.on_press(move |s: &mut State| s.seek_to(ratio));
                }
                stack = stack.child(clickable);
            }
            stack
        }
        _ => col()
            .grow(1.0)
            .min_w(0.0)
            .justify_center()
            .child(mini_karaoke_panel(s, p)),
    };

    let cover_card = col()
        .w(240.0)
        .shrink()
        .gap(14.0)
        .center()
        .child(
            el().size(216.0, 216.0)
                .radius(radius::CANVAS)
                .shadow(0.0, 24.0, rgba(p.shadow_dock.with_alpha(145)))
                .scale(if !s.auto_eco && s.playing {
                    0.99 + (s.bass_energy * 0.035).clamp(0.0, 0.04)
                } else {
                    1.0
                })
                .motion(motion::SNAPPY)
                .child(track_art(
                    tr.art_hex,
                    216.0,
                    radius::CANVAS,
                    s.artwork_for(tr.artwork_url.as_deref()),
                )),
        )
        .child(
            text(tr.title.clone())
                .font(ty::UI_SEMIBOLD)
                .color(rgba(p.text_1))
                .single_line()
                .truncate_fade(),
        )
        .child(
            text(format!(
                "{} / {}",
                format_duration((tr.duration_sec as f32 * s.progress) as u32),
                format_duration(tr.duration_sec)
            ))
            .font(ty::MONO_DATA)
            .color(rgba(p.text_3)),
        );

    let mut root = el()
        .key("karaoke-overlay")
        .w_full()
        .h_full()
        .absolute(0.0, 0.0)
        .radius(radius::CANVAS)
        .clip_rounded(radius::CANVAS)
        .fill(rgba(p.bg_canvas))
        .border(0.5, rgba(p.line_subtle))
        .motion(motion::SETTLE);
    for layer in hero_bg_layers(s, p, tr.art_hex, pulse, true) {
        root = root.child(layer);
    }
    root.child(
        col().w_full().h_full().min_h(0.0).child(top).child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(84.0)
                .pb(96.0)
                .gap(56.0)
                .center_y()
                .child(lyrics_col)
                .child(cover_card),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_md_blocks_handles_release_notes_and_inline_markup() {
        let md = "## Что нового\r\n- **Фикс** `upd-notes` [релиз](https://example.com)\\n  - Вложенный пункт\n1. Второй шаг\n---\n> Важно";
        let blocks = parse_md_blocks(md);
        assert_eq!(blocks[0], MdBlock::Heading("Что нового".to_owned()));
        assert_eq!(
            blocks[1],
            MdBlock::Bullet {
                indent: 0,
                text: "Фикс upd-notes релиз".to_owned(),
            }
        );
        assert_eq!(
            blocks[2],
            MdBlock::Bullet {
                indent: 1,
                text: "Вложенный пункт".to_owned(),
            }
        );
        assert_eq!(
            blocks[3],
            MdBlock::Bullet {
                indent: 0,
                text: "Второй шаг".to_owned(),
            }
        );
        assert_eq!(blocks[4], MdBlock::Rule);
        assert_eq!(blocks[5], MdBlock::Quote("Важно".to_owned()));
        let cmp = parse_md_blocks(
            "**Full Changelog**: https://github.com/rustcloud-app/RustCloud/compare/v0.1.2...v0.1.3",
        );
        assert_eq!(
            cmp,
            vec![MdBlock::Paragraph(
                "Full Changelog: v0.1.2...v0.1.3".to_owned()
            )]
        );
    }
}

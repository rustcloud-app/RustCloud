//! RustCloud desktop client entry point (Phase 2 — live API v2 + SQLite WAL + Keyring backend).
//! Run: `cargo run -p rustcloud-app`
//! Snapshot: `cargo run -p rustcloud-app -- --snap out/rune-home.png --scene home`

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
#[cfg(feature = "test-harness")]
mod harness;
mod icons;
mod logger;
mod screens;
mod state;
mod style;
mod widgets;

use rune::{AppSpec, Tx, Waker};
use rustcloud_core::Route;
use rustcloud_theme::BuiltinTheme;

use crate::backend::{BackendCmd, spawn_backend};
use crate::screens::view;
use crate::state::{State, handle_key};

fn is_headless_arg() -> bool {
    std::env::args().any(|v| {
        matches!(
            v.as_str(),
            "--snap" | "--frames" | "--first-pixels" | "--tree" | "--trace" | "--strip"
        )
    })
}

fn setup(s: &mut State, wake: Waker) {
    // Keep headless snapshots deterministic and offline.
    if is_headless_arg() {
        return;
    }
    s.boot_done = false;
    s.boot_progress = 0.0;
    s.image_cache = Some(rune::ImageCache::new(wake.clone()));
    let handle = spawn_backend(wake);
    let _ = handle.tx.send(BackendCmd::Bootstrap);
    s.cmd_tx = Some(handle.tx);
    s.evt_rx = Some(handle.rx);
}

fn search_ui_sig(s: &State) -> (bool, bool, usize, usize, usize, Option<u64>, bool, bool) {
    (
        s.search_loading,
        s.resolve_loading,
        s.search_results.len(),
        s.search_artists.len(),
        s.search_playlists.len(),
        s.search_results.first().map(|t| t.id),
        s.resolved_item.is_some(),
        s.resolve_error.is_some(),
    )
}

fn poll(s: &mut State, now_secs: f64, tx: &mut Tx) -> bool {
    let prev_lane = s.comment_lane_open;
    let prev_comment = s.active_comment_idx;
    let prev_lyric = (s.active_lyric_line, s.active_lyric_word, s.karaoke_open);
    let prev_search = s.palette_open.then(|| search_ui_sig(s));
    let changed = s.drain_poll(now_secs);
    // Rune lands poll-driven commits instantly unless the handler opts in with `tx.animated()`.
    let search_changed =
        prev_search.is_some() && prev_search != s.palette_open.then(|| search_ui_sig(s));
    let lyric_changed = prev_lyric != (s.active_lyric_line, s.active_lyric_word, s.karaoke_open);
    if s.comment_lane_open != prev_lane
        || s.active_comment_idx != prev_comment
        || lyric_changed
        || search_changed
    {
        tx.animated();
    }
    // Keep Rune's Windows DWM PollPace armed on the monitor's VSync grid (60/120/144 Hz)
    // while boot reveal, long-title marquee, live comment callout, or active search is running.
    if s.needs_animation_tick() {
        tx.wake_after(std::time::Duration::ZERO);
    }
    changed
}

type TrayActionFn = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone, Default)]
struct TrayFlyoutState {
    title: String,
    artist: String,
    art_hex: u32,
    cover: Option<rune::Pixels>,
    progress: f32,
    playing: bool,
    shuffle: bool,
    liked: bool,
    eco: bool,
    on_action: Option<TrayActionFn>,
}

fn tray_menu_row(
    key: &'static str,
    label: &'static str,
    glyph: &'static rune::Icon,
    color: rune::Color,
    highlight: bool,
    hint: Option<&'static str>,
    action: &'static str,
) -> rune::El {
    let mut r = rune::row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .fill(if highlight {
            style::hex_alpha(0xFFFFFF, 14)
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(style::hex_alpha(0xFFFFFF, 22))
        .on_press(move |s: &mut TrayFlyoutState| {
            if let Some(cb) = s.on_action.clone() {
                cb(action);
            }
        })
        .child(rune::icon(glyph, 14.0).color(color).a11y_hidden())
        .child(
            rune::text(label)
                .font(style::ty::CAPTION_MEDIUM)
                .color(color)
                .single_line()
                .grow(1.0)
                .a11y_hidden(),
        );
    if let Some(h) = hint {
        r = r.child(
            rune::text(h)
                .font(style::ty::MONO_MICRO)
                .color(style::hex(0x6E6E75))
                .a11y_hidden(),
        );
    }
    r
}

fn tray_flyout_view(s: &TrayFlyoutState, _cx: &mut rune::Cx<TrayFlyoutState>) -> rune::El {
    let title = if s.title.is_empty() {
        "RustCloud".to_owned()
    } else {
        s.title.clone()
    };
    let artist = if s.artist.is_empty() {
        "Готов к воспроизведению".to_owned()
    } else {
        s.artist.clone()
    };
    let art_hex = if s.art_hex == 0 { 0x9E3608 } else { s.art_hex };
    let prog = s.progress.clamp(0.0, 1.0);
    let play_glyph = if s.playing {
        &icons::PAUSE
    } else {
        &icons::PLAY
    };
    let mini_btn =
        |key: &'static str, glyph: &'static rune::Icon, fg: rune::Color, action: &'static str| {
            rune::el()
                .key(key)
                .role("button")
                .size(28.0, 28.0)
                .radius(8.0)
                .center()
                .hover(style::hex_alpha(0xFFFFFF, 18))
                .on_press(move |st: &mut TrayFlyoutState| {
                    if let Some(cb) = st.on_action.clone() {
                        cb(action);
                    }
                })
                .child(rune::icon(glyph, 14.0).color(fg).a11y_hidden())
        };
    let sep = || {
        rune::el()
            .w_full()
            .h(0.5)
            .fill(style::hex_alpha(0xFFFFFF, 22))
            .a11y_hidden()
    };
    // Match approved `C5` right-side flyout cleanly (real cover art, zero outer halo, no floating X).
    let cover_el = if let Some(ref px) = s.cover {
        rune::el()
            .size(42.0, 42.0)
            .radius(9.0)
            .fill(style::hex(art_hex))
            .border(0.5, style::hex_alpha(0xFFFFFF, 26))
            .clip_rounded(9.0)
            .pixels_fit(px, rune::SurfaceFit::Fill)
    } else {
        rune::el()
            .size(42.0, 42.0)
            .radius(9.0)
            .fill(style::hex(art_hex))
            .border(0.5, style::hex_alpha(0xFFFFFF, 26))
            .center()
            .child(
                rune::icon(&icons::ART_COVER_DISC, 30.0)
                    .color(style::hex_alpha(0xFFFFFF, 110))
                    .a11y_hidden(),
            )
    };
    rune::col()
        .w_full()
        .padding(14.0)
        .gap(11.0)
        .radius(10.0)
        // Pure neutral charcoal (no blue channel tint) matching `bg_dock`.
        .fill(style::hex(0x141414))
        .border(0.75, style::hex(0x2A2A2A))
        .child(
            rune::row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(cover_el)
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            rune::text(title)
                                .font(style::ty::UI_MEDIUM)
                                .color(style::hex(0xF5F5F5))
                                .single_line()
                                .truncate_fade(),
                        )
                        .child(
                            rune::text(artist)
                                .font(style::ty::CAPTION)
                                .color(style::hex(0x909090))
                                .single_line()
                                .truncate_fade(),
                        ),
                )
                .child(
                    rune::el()
                        .key("tray-close")
                        .role("button")
                        .label("Закрыть меню")
                        .size(24.0, 24.0)
                        .radius(6.0)
                        .center()
                        .hover(style::hex(0x262626))
                        .on_press(|st: &mut TrayFlyoutState| {
                            if let Some(cb) = st.on_action.clone() {
                                cb("close");
                            }
                        })
                        .child(
                            rune::icon(&icons::CLOSE, 11.0)
                                .color(style::hex(0x888888))
                                .a11y_hidden(),
                        ),
                ),
        )
        .child(
            rune::el()
                .w_full()
                .h(3.0)
                .radius(1.5)
                .fill(style::hex_alpha(0xFFFFFF, 26))
                .clip_rounded(1.5)
                .child(
                    rune::row()
                        .w_full()
                        .h(3.0)
                        .child(
                            rune::el()
                                .grow(prog.max(0.001))
                                .h(3.0)
                                .fill(style::hex(0xFF5500)),
                        )
                        .child(rune::el().grow((1.0 - prog).max(0.001)).h(3.0)),
                ),
        )
        .child(
            rune::row()
                .w_full()
                .justify_center()
                .center_y()
                .gap(10.0)
                .child(mini_btn(
                    "tray-shuf",
                    &icons::SHUFFLE,
                    if s.shuffle {
                        style::hex(0xFF5500)
                    } else {
                        style::hex(0x8E8E95)
                    },
                    "shuffle",
                ))
                .child(mini_btn(
                    "tray-prev",
                    &icons::PREV,
                    style::hex(0xE8E8EC),
                    "prev",
                ))
                .child(
                    rune::el()
                        .key("tray-play")
                        .role("button")
                        .label(if s.playing {
                            "Пауза"
                        } else {
                            "Играть"
                        })
                        .size(38.0, 38.0)
                        .radius(19.0)
                        .center()
                        .fill(style::hex(0xFF5500))
                        .hover(style::hex(0xFF6B2B))
                        .on_press(|st: &mut TrayFlyoutState| {
                            if let Some(cb) = st.on_action.clone() {
                                cb("play_pause");
                            }
                        })
                        .child(
                            rune::icon(play_glyph, 15.0)
                                .color(style::hex(0xFFFFFF))
                                .a11y_hidden(),
                        ),
                )
                .child(mini_btn(
                    "tray-next",
                    &icons::NEXT,
                    style::hex(0xE8E8EC),
                    "next",
                ))
                .child(mini_btn(
                    "tray-like",
                    if s.liked {
                        &icons::HEART_FILL
                    } else {
                        &icons::HEART_LINE
                    },
                    if s.liked {
                        style::hex(0xFF5500)
                    } else {
                        style::hex(0x8E8E95)
                    },
                    "like",
                )),
        )
        .child(sep())
        .child(
            rune::col()
                .w_full()
                .gap(2.0)
                .child(tray_menu_row(
                    "tray-open",
                    "Открыть RustCloud",
                    &icons::EXPAND,
                    style::hex(0xE8E8EC),
                    true,
                    None,
                    "open",
                ))
                .child(tray_menu_row(
                    "tray-karaoke",
                    "Караоке",
                    &icons::LYRICS,
                    style::hex(0xC8C8CE),
                    false,
                    Some("Ctrl L"),
                    "karaoke",
                ))
                .child(tray_menu_row(
                    "tray-wave",
                    "Моя волна",
                    &icons::RADIO,
                    style::hex(0xFF6B2B),
                    false,
                    None,
                    "wave",
                ))
                .child(tray_menu_row(
                    "tray-eco",
                    if s.eco {
                        "Тихий режим · вкл"
                    } else {
                        "Тихий режим (Eco)"
                    },
                    &icons::BOLT,
                    if s.eco {
                        style::hex(0xFF6B2B)
                    } else {
                        style::hex(0xC8C8CE)
                    },
                    false,
                    None,
                    "eco",
                )),
        )
        .child(sep())
        .child(tray_menu_row(
            "tray-quit",
            "Выйти из RustCloud",
            &icons::CLOSE,
            style::hex(0xFF6B57),
            false,
            None,
            "quit",
        ))
}

fn make_tray_icon() -> rune::TrayIcon {
    static TRAY_RGBA: &[u8] = include_bytes!("../assets/tray_32.rgba");
    rune::TrayIcon::rgba(32, 32, TRAY_RGBA.to_vec())
}

fn main() {
    #[cfg(feature = "test-harness")]
    if std::env::args().any(|v| v == "--self-test") {
        let code = harness::run_self_test();
        std::process::exit(if code == std::process::ExitCode::SUCCESS {
            0
        } else {
            1
        });
    }
    let headless = is_headless_arg();
    let _single_instance = if !headless {
        match rustcloud_platform::SingleInstanceGuard::acquire(
            "Local\\RustCloudSingleInstance",
            "RustCloud",
        ) {
            Some(guard) => Some(guard),
            None => return,
        }
    } else {
        None
    };
    let spec = AppSpec::<State> {
        min_size: Some((1160.0, 700.0)),
        fonts: style::FONTS,
        families: style::FAMILIES,
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(handle_key),
        scenes: &[
            ("onboarding", |s| s.route = Route::Onboarding),
            ("boot-echo", |s| {
                s.route = Route::Home;
                s.boot_done = false;
                s.boot_progress = 0.32;
            }),
            ("boot-glide", |s| {
                s.route = Route::Home;
                s.boot_done = false;
                s.boot_progress = 0.70;
            }),
            ("home", |s| s.route = Route::Home),
            ("home-profile", |s| {
                s.route = Route::Home;
                s.auth_user = Some("0DNN0KIЙ B0JIK".to_owned());
                s.profile = Some(crate::backend::UiProfile {
                    id: 0,
                    username: "0DNN0KIЙ B0JIK".to_owned(),
                    avatar_url: None,
                    banner_url: None,
                    followers: 128,
                    tracks_count: 14,
                });
            }),
            ("trends", |s| s.route = Route::Trends),
            ("light", |s| {
                s.route = Route::Home;
                s.theme = BuiltinTheme::SoundCloudLight;
            }),
            ("feed", |s| s.route = Route::Feed),
            ("library", |s| s.route = Route::Library),
            ("track", |s| {
                s.route = Route::Track;
                s.eco_background = false;
            }),
            ("collapsed", |s| {
                s.route = Route::Home;
                s.sidebar_collapsed = true;
            }),
            ("settings", |s| s.route = Route::Settings),
            ("playback", |s| {
                s.route = Route::Settings;
                s.settings_section = state::SettingsSection::Playback;
            }),
            ("auth", |s| {
                s.route = Route::Settings;
                s.auth_modal_open = true;
            }),
            ("auth-long", |s| {
                s.route = Route::Settings;
                s.auth_modal_open = true;
                s.oauth_input =
                    rune::SecretInput::new("2-999999-".to_owned() + &"a".repeat(140)).single_line();
            }),
            ("long-title", |s| {
                s.route = Route::Settings;
                s.tracks[0].title =
                    "Nafe Smallz - Know me better (Louca's Groove Edit) [FREE DL]".to_owned();
                s.marquee_offset = 0.0;
            }),
            ("queue", |s| {
                s.route = Route::Home;
                s.queue_open = true;
            }),
            ("artist", |s| {
                s.active_artist = Some(crate::backend::demo_ui_artist());
                s.route = Route::Artist;
            }),
            ("playlist", |s| {
                let tracks = crate::backend::demo_ui_tracks();
                s.active_mix = Some(crate::backend::UiMix {
                    tag: "Плейлист".to_owned(),
                    title: "Ночной кодинг".to_owned(),
                    subtitle: "ODNH0KИЙ B0JIK".to_owned(),
                    owner_id: Some(1),
                    bg_hex: 0x132422,
                    accent_hex: 0x2D8A7E,
                    artwork_url: None,
                    first_track: tracks.first().cloned(),
                    tracks,
                });
                s.route = Route::Playlist;
            }),
            ("palette", |s| {
                s.route = Route::Home;
                s.palette_open = true;
                s.search_input.text = "kaito".to_owned();
                let tracks = crate::backend::demo_ui_tracks();
                s.search_results = tracks.iter().take(3).cloned().collect();
                s.search_artists = vec![
                    crate::backend::demo_ui_artist(),
                    crate::backend::UiArtist {
                        id: 7702,
                        username: "kaito.dub".to_owned(),
                        followers: 2800,
                        track_count: 11,
                        accent_hex: 0x2D8A7E,
                        ..Default::default()
                    },
                    crate::backend::UiArtist {
                        id: 7703,
                        username: "kaito archive".to_owned(),
                        followers: 940,
                        track_count: 6,
                        accent_hex: 0x7A68C8,
                        ..Default::default()
                    },
                ];
                s.search_playlists = crate::backend::demo_ui_artist()
                    .playlists
                    .into_iter()
                    .take(3)
                    .collect();
            }),
            ("create-pl", |s| {
                s.route = Route::Library;
                s.create_pl_open = true;
                s.pl_title_input.text = "Ночные поездки".to_owned();
            }),
            ("add-pl", |s| {
                s.route = Route::Track;
                let cur = s.current_track().clone();
                s.playlists.insert(
                    0,
                    crate::backend::UiPlaylist {
                        id: Some(crate::backend::LOCAL_PLAYLIST_ID_BASE),
                        title: "Ночной кодинг".to_owned(),
                        track_count: 1,
                        color_hex: 0x2D8A7E,
                        artwork_url: None,
                        tracks: vec![cur.clone()],
                    },
                );
                s.playlists.insert(
                    1,
                    crate::backend::UiPlaylist {
                        id: Some(crate::backend::LOCAL_PLAYLIST_ID_BASE + 1),
                        title: "Дорога домой".to_owned(),
                        track_count: 0,
                        color_hex: 0x9E3608,
                        artwork_url: None,
                        tracks: Vec::new(),
                    },
                );
                s.add_pl_track = Some(cur);
            }),
            ("track-callout", |s| {
                s.route = Route::Track;
                s.progress = 96.0 / 258.0;
                s.active_comment_idx = Some(1);
                s.comment_track_id = s.current_track().id;
                s.comment_seen_ids.insert(1);
                s.comment_shown_at = -2.0;
                s.comment_opacity = 1.0;
                s.comment_lane_open = true;
            }),
            ("lyrics-wrap", |s| {
                s.route = Route::Track;
                let tid = s.current_track().id;
                let doc = rustcloud_core::parse_lrc(
                    "[00:00.00] Забиваюсь в угол, слепит глаза зарево\n[00:04.00] И любить здесь некого, и свежее дерьмо курить здесь палево\n[00:08.00] Boy\n[00:12.00] Еле дыша, вступаю в тихий транс\n[00:16.00] Когда во тьме горит свеча, танцую этот вальс один\n",
                    "lrclib",
                    60_000,
                );
                s.tracks[s.active_track].duration_sec = 60;
                s.queue[s.active_queue_idx].duration_sec = 60;
                s.tracks[s.active_track].title =
                    "@cony@quko@santa SAMPLES FOR CHRISTMAS YESSS!!!".to_owned();
                s.queue[s.active_queue_idx].title = s.tracks[s.active_track].title.clone();
                s.lyrics_track_id = tid;
                s.lyrics = backend::LyricsStatus::Ready(doc);
                s.active_lyric_line = Some(1);
                s.active_lyric_word = Some(2);
                s.progress = 5.0 / 60.0;
            }),
            ("karaoke-wrap", |s| {
                s.route = Route::Track;
                s.karaoke_open = true;
                let tid = s.current_track().id;
                let doc = rustcloud_core::parse_lrc(
                    "[00:00.00] Забиваюсь в угол, слепит глаза зарево\n[00:04.00] И любить здесь некого, и свежее дерьмо курить здесь палево\n[00:08.00] Boy\n[00:12.00] Еле дыша, вступаю в тихий транс\n[00:16.00] Когда во тьме горит свеча, танцую этот вальс один\n",
                    "lrclib",
                    60_000,
                );
                s.tracks[s.active_track].duration_sec = 60;
                s.queue[s.active_queue_idx].duration_sec = 60;
                s.lyrics_track_id = tid;
                s.lyrics = backend::LyricsStatus::Ready(doc);
                s.active_lyric_line = Some(1);
                s.active_lyric_word = Some(2);
                s.progress = 5.0 / 60.0;
            }),
            ("karaoke-aurora", |s| {
                s.route = Route::Track;
                s.karaoke_open = true;
                s.hero_bg_effect = rustcloud_core::HeroBgEffect::Aurora;
                s.clock_secs = 2.4;
                s.cover_palette = [0x4B82A4, 0x7A543E, 0x3D5566, 0xA89C8F];
                let tid = s.current_track().id;
                let doc = rustcloud_core::parse_lrc(
                    "[00:00.00] Там, где падает луна, я люблю смотреть на...\n[00:04.00] Похуй ваше время\n[00:08.00] Забиваюсь в угол, слепит глаза зарево\n",
                    "lrclib",
                    60_000,
                );
                s.tracks[s.active_track].duration_sec = 60;
                s.queue[s.active_queue_idx].duration_sec = 60;
                s.lyrics_track_id = tid;
                s.lyrics = backend::LyricsStatus::Ready(doc);
                s.active_lyric_line = Some(1);
                s.active_lyric_word = Some(1);
                s.progress = 5.0 / 60.0;
            }),
            ("shortcuts", |s| {
                s.route = Route::Settings;
                s.settings_section = state::SettingsSection::Shortcuts;
            }),
            ("audio-dd", |s| {
                s.route = Route::Settings;
                s.settings_section = state::SettingsSection::Playback;
                s.output_devices = vec![
                    "Динамики (High Definition Audio)".to_owned(),
                    "Headphones (High Definition Audio)".to_owned(),
                ];
                s.output_device = Some("Headphones (High Definition Audio)".to_owned());
                s.audio_dropdown_open = true;
            }),
            ("storage", |s| {
                s.route = Route::Settings;
                s.settings_section = state::SettingsSection::Storage;
                s.storage_stats = crate::backend::demo_storage_stats();
            }),
        ],
        ..AppSpec::new("RustCloud", (1440.0, 900.0), State::default, view)
    };
    #[cfg(target_os = "windows")]
    if !headless {
        // Rune does not auto-load the .exe icon resource; bind resource id 1 from icon.rc.
        rune::set_app_icon_resource(1);
    }
    let mut app = rune::App::new(spec)
        .titlebar(rune::Titlebar::new(36.0).controls(false))
        .keep_running()
        .on_close(|s: &mut State, _tx: &mut Tx| s.set_background_eco(true));
    let _tray = if !headless {
        let handle = app.handle();
        let flyout_open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flyout_spec =
            rune::OverlaySpec::new("rustcloud-tray", (264.0, 360.0), tray_flyout_view)
                .interactive(true)
                .sizing(rune::ContentSizing::FitHeight)
                .options(rune::OverlayOptions {
                    placement: Some(rune::OverlayPlacement::AtPointer {
                        offset: (0.0, -10.0),
                    }),
                    display: rune::DisplayTarget::UnderPointer,
                    level: rune::OverlayLevel::AboveOverlays,
                    keys: rune::KeyPolicy::None,
                    input: rune::OverlayInput::All,
                    ..Default::default()
                });
        let flyout = app.overlay(flyout_spec, TrayFlyoutState::default());
        let flyout_for_cb = flyout.clone();
        let open_for_cb = std::sync::Arc::clone(&flyout_open);
        let handle_for_cb = handle.clone();
        let on_action: TrayActionFn = std::sync::Arc::new(move |action: &str| {
            open_for_cb.store(false, std::sync::atomic::Ordering::Release);
            flyout_for_cb.hide();
            match action {
                "open" => {
                    handle_for_cb.open();
                    handle_for_cb.update(|s, _| s.set_background_eco(false));
                }
                "play_pause" => handle_for_cb.update(|s, _| s.toggle_playing()),
                "prev" => handle_for_cb.update(|s, _| s.step_track(-1)),
                "next" => handle_for_cb.update(|s, _| s.step_track(1)),
                "shuffle" => handle_for_cb.update(|s, _| s.shuffle = !s.shuffle),
                "like" => handle_for_cb.update(|s, _| {
                    let id = s.current_track().id;
                    s.toggle_like_id(id);
                }),
                "eco" => handle_for_cb.update(|s, _| {
                    s.eco_background = !s.eco_background;
                    s.set_background_eco(s.eco_background);
                }),
                "karaoke" => {
                    handle_for_cb.open();
                    handle_for_cb.update(|s, _| {
                        s.set_background_eco(false);
                        s.karaoke_open = true;
                        s.fetch_lyrics_for_current();
                    });
                }
                "wave" => {
                    handle_for_cb.open();
                    handle_for_cb.update(|s, _| {
                        s.set_background_eco(false);
                        s.start_wave(rustcloud_core::WaveMood::MyWave);
                    });
                }
                "quit" => handle_for_cb.quit(),
                _ => {}
            }
        });
        flyout.update(move |st, _| {
            st.on_action = Some(std::sync::Arc::clone(&on_action));
        });
        // Leave native Win32 menu empty so right-click fires MenuOpened and opens our custom GPU flyout.
        let tray_spec = rune::TraySpec::new("app.rustcloud", "RustCloud", make_tray_icon())
            .tooltip("RustCloud");
        rune::Tray::new(tray_spec, move |event| match event {
            rune::TrayEvent::Activate { .. } => {
                flyout_open.store(false, std::sync::atomic::Ordering::Release);
                flyout.hide();
                handle.open();
                handle.update(|s, _| s.set_background_eco(false));
            }
            rune::TrayEvent::MenuOpened => {
                let was_open = flyout_open.load(std::sync::atomic::Ordering::Acquire);
                if was_open {
                    flyout_open.store(false, std::sync::atomic::Ordering::Release);
                    flyout.hide();
                } else {
                    flyout_open.store(true, std::sync::atomic::Ordering::Release);
                    let f = flyout.clone();
                    handle.update(move |s, _| {
                        let cur = s.current_track();
                        let title = cur.title.clone();
                        let artist = cur.artist.clone();
                        let art_hex = cur.art_hex;
                        let cover = s
                            .artwork_for(cur.artwork_url.as_deref())
                            .map(|img| img.pixels().clone());
                        let liked = cur.liked;
                        let progress = s.progress;
                        let playing = s.playing;
                        let shuffle = s.shuffle;
                        let eco = s.eco_background || s.auto_eco;
                        f.update(move |st, _| {
                            st.title = title;
                            st.artist = artist;
                            st.art_hex = art_hex;
                            st.cover = cover;
                            st.liked = liked;
                            st.progress = progress;
                            st.playing = playing;
                            st.shuffle = shuffle;
                            st.eco = eco;
                        });
                        f.show();
                    });
                }
            }
            _ => {}
        })
        .ok()
    } else {
        None
    };
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    use rune::{Env, Runtime};
    use rustcloud_core::{Genre, WaveformStyle};

    use crate::backend::{BackendEvent, UiTrack};

    fn make_rt(state: State) -> Runtime<State> {
        let mut rt = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn onboarding_guest_navigates_to_home() {
        let s = State {
            route: Route::Onboarding,
            onboarding_step: 2,
            ..State::default()
        };
        let mut rt = make_rt(s);
        click(&mut rt, "onb-guest");
        assert_eq!(rt.state.route, Route::Home);
    }

    #[test]
    fn play_button_toggles_playback_state() {
        let mut rt = make_rt(State::default());
        assert!(rt.state.playing);
        click(&mut rt, "play-btn");
        assert!(!rt.state.playing);
        click(&mut rt, "play-btn");
        assert!(rt.state.playing);
    }

    #[test]
    fn comment_lane_and_carousel_interpolate_smoothly() {
        // 1. Live comment lane expands & collapses smoothly through the REAL `poll()` path
        //    (no fake click input — `poll()` must opt in via `tx.animated()`).
        let s = State {
            route: Route::Track,
            comment_lane_open: false,
            active_comment_idx: None,
            progress: 96.0 / 258.0,
            ..State::default()
        };
        let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(false, 1.0));
        rt.poll = Some(poll);
        // Settle initial frame before comment arrives (progress nudged back 1s first).
        let ts_sec = rt.state.comments[1].timestamp_sec;
        let dur = rt.state.current_track().duration_sec;
        rt.state.progress = ts_sec.saturating_sub(2) as f32 / dur as f32;
        rt.frame(0.0);
        let y_start = rt.find("cmt-0").expect("cmt-0").1;

        // Cross exact comment timestamp on a poll frame -> opens smoothly (not instant snap!).
        rt.state.progress = ts_sec as f32 / dur as f32;
        rt.frame(1.0 / 60.0);
        let y_open_mid = rt.find("cmt-0").expect("cmt-0").1;
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let y_open_end = rt.find("cmt-0").expect("cmt-0").1;
        assert!(
            y_open_mid > y_start + 1.0 && y_open_mid < y_open_end - 10.0,
            "expected smooth poll-driven open: start={y_start} mid={y_open_mid} end={y_open_end}"
        );
        assert!(
            (y_open_end - y_start - 58.0).abs() < 1.5,
            "expected 58px expansion, got {}",
            y_open_end - y_start
        );

        // Once the comment finishes showing and exits on an empty gap, `poll()` collapses smoothly.
        rt.state.comment_shown_at = -20.0;
        rt.state.comment_exit_at = Some(-5.0);
        rt.state.comment_next_idx = None;
        rt.state.comment_seen_ids = (0..rt.state.comments.len()).collect();
        rt.frame(1.0 / 60.0);
        let y_close_mid = rt.find("cmt-0").expect("cmt-0").1;
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let y_close_end = rt.find("cmt-0").expect("cmt-0").1;
        assert!(
            y_close_mid < y_open_end - 1.0 && y_close_mid > y_start + 10.0,
            "expected smooth poll-driven close: end={y_open_end} mid={y_close_mid} start={y_start}"
        );
        assert!(
            (y_close_end - y_start).abs() < 1.5,
            "expected return to start height, got {} vs {}",
            y_close_end,
            y_start
        );

        // 2. Home carousel scrolls 1:1 during drag and hands off seamlessly to native `tx.fling`
        //    (monotonic exponential deceleration, zero brake-then-accelerate stutter).
        let mut s2 = State::default();
        s2.home_mixes = (0..10)
            .map(|i| crate::backend::UiMix {
                tag: "Микс".to_owned(),
                title: format!("Mix {i}"),
                subtitle: "Artist".to_owned(),
                owner_id: None,
                bg_hex: 0x222222,
                accent_hex: 0xFF5500,
                artwork_url: None,
                first_track: s2.tracks.first().cloned(),
                tracks: s2.tracks.clone(),
            })
            .collect();
        let mut rt2 = Runtime::new(s2, view, (1440.0, 900.0), Env::new(false, 1.0));
        rt2.frame(0.0);
        let (sx, sy) = rt2.find("mix-carousel").expect("mix-carousel");
        rt2.pointer_down(sx, sy);
        for step in 1..=6 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            rt2.pointer_move(sx - step as f32 * 30.0, sy);
            rt2.frame(1.0 / 60.0);
        }
        let x_drag = rt2.state.mix_carousel.scroll_x;
        assert!(
            (x_drag - 180.0).abs() < 2.0,
            "expected 1:1 drag, got {x_drag}"
        );
        rt2.pointer_up(sx - 180.0, sy);
        let mut coast = Vec::new();
        for _ in 0..10 {
            rt2.frame(1.0 / 60.0);
            coast.push(rt2.state.mix_carousel.scroll_x);
        }
        let dx0 = coast[0] - x_drag;
        let dx1 = coast[1] - coast[0];
        let dx9 = coast[9] - coast[8];
        assert!(
            dx0 > 15.0 && dx1 < dx0 && dx9 < dx1 && dx9 > 0.0,
            "expected seamless fling decay: dx0={dx0} dx1={dx1} dx9={dx9} coast={coast:?}"
        );
    }

    #[test]
    fn waveform_mode_cycles_all_three_styles() {
        let mut rt = make_rt(State::default());
        assert_eq!(rt.state.waveform, WaveformStyle::Pulse);
        click(&mut rt, "dock-wave-mode");
        assert_eq!(rt.state.waveform, WaveformStyle::Fft);
        click(&mut rt, "dock-wave-mode");
        assert_eq!(rt.state.waveform, WaveformStyle::Line);
        click(&mut rt, "dock-wave-mode");
        assert_eq!(rt.state.waveform, WaveformStyle::Pulse);
    }

    #[test]
    fn genre_chip_filters_trending_list() {
        let s = State {
            route: Route::Trends,
            ..State::default()
        };
        let mut rt = make_rt(s);
        click(&mut rt, "genre-Брейкбит");
        assert_eq!(rt.state.genre, Genre::Breakbeat);
    }

    #[test]
    fn queue_drawer_and_sidebar_toggle() {
        let mut rt = make_rt(State::default());
        assert!(!rt.state.queue_open);
        click(&mut rt, "queue-toggle");
        assert!(rt.state.queue_open);
        assert!(rt.find("queue-drawer").is_some());
        click(&mut rt, "queue-close");
        assert!(!rt.state.queue_open);

        assert!(!rt.state.sidebar_collapsed);
        click(&mut rt, "sidebar-toggle");
        assert!(rt.state.sidebar_collapsed);
    }

    #[test]
    fn settings_theme_switch_toggles_light_and_dark() {
        let s = State {
            route: Route::Settings,
            ..State::default()
        };
        let mut rt = make_rt(s);
        click(&mut rt, "set-theme-seg-1");
        assert_eq!(rt.state.theme, BuiltinTheme::SoundCloudLight);
        click(&mut rt, "set-theme-seg-0");
        assert_eq!(rt.state.theme, BuiltinTheme::SoundCloudDark);
    }

    #[test]
    fn clicking_trending_row_opens_track_stage() {
        let s = State {
            route: Route::Trends,
            ..State::default()
        };
        let mut rt = make_rt(s);
        click(&mut rt, "trend-2");
        assert_eq!(rt.state.route, Route::Track);
        assert_eq!(rt.state.active_track, 2);
    }

    #[test]
    fn keyboard_shortcuts_toggle_palette_and_playback() {
        use rune::{Key, KeyEvent, Mods};
        let mut s = State::default();
        assert!(state::apply_key(
            &mut s,
            &KeyEvent {
                key: Key::Text("k".into()),
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            },
        ));
        assert!(s.palette_open);
        assert!(state::apply_key(
            &mut s,
            &KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            },
        ));
        assert!(!s.palette_open);
        assert!(s.playing);
        assert!(state::apply_key(
            &mut s,
            &KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            },
        ));
        assert!(!s.playing);
    }

    #[test]
    fn search_palette_animates_async_results_via_poll() {
        let mut rt = Runtime::new(
            State::default(),
            view,
            (1440.0, 900.0),
            Env::new(false, 1.0),
        );
        // Poll-driven async SearchResults smoothly resize `palette-card` and clear `search_loading`.
        rt.poll = Some(poll);
        rt.state.palette_open = true;
        rt.state.search_input.text = "ambient".to_owned();
        rt.state.search_loading = true;
        let (evt_tx, evt_rx) = mpsc::channel();
        rt.state.evt_rx = Some(evt_rx);
        rt.frame(0.0);
        assert!(rt.find("palette-loading-bar").is_some());
        let y_before = rt.find("palette-search").expect("palette-search").1;
        let tracks = rt.state.tracks.iter().take(3).cloned().collect();
        let artists = vec![crate::backend::UiArtist {
            id: 1,
            username: "Artist".to_owned(),
            followers: 100,
            track_count: 5,
            accent_hex: 0xFF5500,
            ..Default::default()
        }];
        evt_tx
            .send(BackendEvent::SearchResults {
                req_id: 0,
                tracks,
                artists,
                playlists: Vec::new(),
            })
            .expect("send search results");
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.search_loading);
        assert!(rt.find("palette-loading-bar").is_none());
        let y_mid = rt.find("palette-search").expect("palette-search").1;
        for _ in 0..24 {
            rt.frame(1.0 / 60.0);
        }
        let y_after = rt.find("palette-search").expect("palette-search").1;
        assert!(
            y_after < y_before - 20.0 && y_mid < y_before - 1.0 && y_mid > y_after + 5.0,
            "expected smooth palette resize: before={y_before} mid={y_mid} after={y_after}"
        );
    }

    #[test]
    fn dock_controls_do_not_overlap() {
        let rt = make_rt(State::default());
        let like_x = rt.find("dock-like").expect("dock-like").0;
        let dislike_x = rt.find("dock-dislike").expect("dock-dislike").0;
        let add_x = rt.find("dock-add-pl").expect("dock-add-pl").0;
        let shuffle_x = rt.find("dock-shuffle").expect("dock-shuffle").0;
        assert!(
            dislike_x - like_x >= 28.0,
            "like/dislike too close: {like_x} {dislike_x}"
        );
        assert!(
            add_x - dislike_x >= 28.0,
            "dislike/add too close: {dislike_x} {add_x}"
        );
        assert!(
            shuffle_x - add_x >= 28.0,
            "add/shuffle overlap: {add_x} {shuffle_x}"
        );
    }

    #[test]
    fn search_debounce_fires_after_deadline_and_drops_stale_results() {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let mut s = State {
            cmd_tx: Some(cmd_tx),
            evt_rx: Some(evt_rx),
            ..State::default()
        };

        s.search_input.text = "ambient".to_owned();
        s.queue_search();
        assert!(!s.drain_poll(0.10));
        while let Ok(cmd) = cmd_rx.try_recv() {
            assert!(
                !matches!(cmd, BackendCmd::Search { .. }),
                "search must not fire before debounce deadline"
            );
        }

        assert!(s.drain_poll(0.35));
        let mut saw_search = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            if matches!(cmd, BackendCmd::Search { req_id: 1, .. }) {
                saw_search = true;
            }
        }
        assert!(saw_search, "debounced search dispatched");

        // Simulate a newer search superseding req_id 1.
        s.search_req_id = 2;
        let stale = UiTrack {
            id: 999,
            title: "Stale".to_owned(),
            ..s.tracks[0].clone()
        };
        evt_tx
            .send(BackendEvent::SearchResults {
                req_id: 1,
                tracks: vec![stale],
                artists: Vec::new(),
                playlists: Vec::new(),
            })
            .expect("send stale event");
        assert!(s.drain_poll(0.40));
        assert!(s.search_results.is_empty());
    }

    #[test]
    fn marquee_scrolls_only_long_titles_when_enabled() {
        let short = "Warm Kernel";
        assert_eq!(state::compute_marquee_offset(short, 3.0, true), 0.0);

        let long = "Nafe Smallz - Know me better (Louca's Groove Edit) [FREE DL]";
        assert_eq!(state::compute_marquee_offset(long, 2.0, false), 0.0);
        assert_eq!(state::compute_marquee_offset(long, 0.5, true), 0.0);
        assert!(state::compute_marquee_offset(long, 3.0, true) > 10.0);
    }

    #[test]
    fn settings_sidebar_switches_sections_and_opens_auth_modal() {
        let s = State {
            route: Route::Settings,
            ..State::default()
        };
        let mut rt = make_rt(s);
        assert_eq!(
            rt.state.settings_section,
            state::SettingsSection::Appearance
        );
        click(&mut rt, "set-cat-playback");
        assert_eq!(rt.state.settings_section, state::SettingsSection::Playback);
        click(&mut rt, "set-cat-account");
        assert_eq!(rt.state.settings_section, state::SettingsSection::Account);
        click(&mut rt, "open-signin-btn");
        assert!(rt.state.auth_modal_open);
        click(&mut rt, "auth-close");
        assert!(!rt.state.auth_modal_open);
    }

    #[test]
    fn settings_playback_switches_eq_preset() {
        use rustcloud_audio::EqPreset;
        let s = State {
            route: Route::Settings,
            settings_section: state::SettingsSection::Playback,
            ..State::default()
        };
        let mut rt = make_rt(s);
        assert_eq!(rt.state.eq_preset, EqPreset::Flat);
        click(&mut rt, "eq-1");
        assert_eq!(rt.state.eq_preset, EqPreset::Bass);
        click(&mut rt, "eq-3");
        assert_eq!(rt.state.eq_preset, EqPreset::Electronic);
        click(&mut rt, "eq-5");
        assert_eq!(rt.state.eq_preset, EqPreset::LateNight);
    }

    #[test]
    fn mouse_back_forward_buttons_navigate_history() {
        use rune::{Key, KeyEvent, Mods, PointerButton};
        let mut rt = make_rt(State::default());
        click(&mut rt, "nav-feed");
        click(&mut rt, "nav-library");
        assert_eq!(rt.state.route, Route::Library);

        // Mouse button 4 (Back) over the canvas.
        let (x, y) = rt.find("canvas").expect("canvas");
        rt.pointer_move(x, y);
        rt.button_down(x, y, PointerButton::Back);
        rt.button_up(x, y, PointerButton::Back);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.route, Route::Feed);

        // Mouse button 5 (Forward) over the canvas.
        rt.button_down(x, y, PointerButton::Forward);
        rt.button_up(x, y, PointerButton::Forward);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.route, Route::Library);

        // BrowserBack / BrowserForward key fallback.
        assert!(state::apply_key(
            &mut rt.state,
            &KeyEvent {
                key: Key::BrowserBack,
                mods: Mods::default(),
            },
        ));
        assert_eq!(rt.state.route, Route::Feed);
        assert!(state::apply_key(
            &mut rt.state,
            &KeyEvent {
                key: Key::BrowserForward,
                mods: Mods::default(),
            },
        ));
        assert_eq!(rt.state.route, Route::Library);
    }

    #[test]
    fn long_oauth_token_keeps_connect_button_inside_modal() {
        let s = State {
            route: Route::Settings,
            auth_modal_open: true,
            auth_step: 1,
            oauth_input: rune::SecretInput::new("2-999999-".to_owned() + &"a".repeat(140))
                .single_line(),
            ..State::default()
        };
        let rt = make_rt(s);
        let (btn_x, _) = rt.find("auth-connect-btn").expect("auth-connect-btn");
        let (paste_x, _) = rt.find("auth-paste-btn").expect("auth-paste-btn");
        // Modal is 440px centered in 1440px => [500, 940].
        assert!(
            btn_x > 500.0 && btn_x < 940.0,
            "connect button pushed out of modal: x={btn_x}"
        );
        assert!(
            paste_x > 500.0 && paste_x < 940.0,
            "paste button pushed out of modal: x={paste_x}"
        );
    }

    #[test]
    fn auth_success_closes_modal_and_error_keeps_it_open() {
        let mut s = State {
            auth_modal_open: true,
            ..State::default()
        };
        s.apply_event(BackendEvent::AuthStatus {
            username: None,
            error: Some("bad token".to_owned()),
        });
        assert!(s.auth_modal_open);

        s.apply_event(BackendEvent::AuthStatus {
            username: Some("demo_user".to_owned()),
            error: None,
        });
        assert!(!s.auth_modal_open);
        assert_eq!(s.auth_user.as_deref(), Some("demo_user"));
    }

    #[test]
    fn custom_eq_fader_switches_to_custom_and_resets() {
        use rustcloud_audio::EqPreset;
        assert_eq!(state::magnetic_eq_gain(0.51), 0.0); // magnetic detent near 0 dB
        assert_eq!(state::magnetic_eq_gain(0.25), 6.0); // magnetic detent at +6 dB
        assert_eq!(state::magnetic_eq_gain(0.75), -6.0); // magnetic detent at -6 dB
        assert_eq!(state::magnetic_eq_gain(0.0), 12.0);
        assert_eq!(state::magnetic_eq_gain(1.0), -12.0);

        let s = State {
            route: Route::Settings,
            settings_section: state::SettingsSection::Playback,
            ..State::default()
        };
        let mut rt = make_rt(s);
        let (x, y) = rt.find("eq-band-0").expect("eq-band-0");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y - 35.0);
        rt.pointer_up(x, y - 35.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.eq_preset, EqPreset::Custom);
        assert!(rt.state.eq_gains[0] > 3.0);
        click(&mut rt, "eq-reset");
        assert_eq!(rt.state.eq_preset, EqPreset::Flat);
        assert_eq!(rt.state.eq_gains, [0.0; 10]);
    }

    #[test]
    fn quick_picks_keep_equal_width_for_long_titles() {
        let mut s = State::default();
        s.tracks[2].title =
            "Meslow - I Want To Thank You (Edit) [SUPPORTED BY FRANKY RIZARDO]".to_owned();
        let rt = make_rt(s);
        let (x0, _) = rt.find("qp-0").expect("qp-0");
        let (x1, _) = rt.find("qp-1").expect("qp-1");
        let (x2, _) = rt.find("qp-2").expect("qp-2");
        let (x3, _) = rt.find("qp-3").expect("qp-3");
        assert!(
            (x0 - x2).abs() < 1.0 && (x1 - x3).abs() < 1.0,
            "quick picks columns misaligned: x0={x0}, x2={x2}, x1={x1}, x3={x3}"
        );
    }

    #[test]
    fn audio_state_syncs_progress_and_auto_advances() {
        let mut s = State::default();
        let first_id = s.tracks[0].id;
        s.apply_event(BackendEvent::AudioState {
            track_id: first_id,
            playing: true,
            position_secs: 50.0,
            duration_secs: 200.0,
            finished: false,
        });
        assert!((s.progress - 0.25).abs() < 0.001);
        assert_eq!(s.tracks[0].duration_sec, 200);

        s.apply_event(BackendEvent::AudioState {
            track_id: first_id,
            playing: false,
            position_secs: 200.0,
            duration_secs: 200.0,
            finished: true,
        });
        assert_eq!(s.active_track, 1);
    }

    #[test]
    fn media_keys_and_background_eco_preserve_user_pref() {
        use rune::{Key, KeyEvent, MediaKey, Mods};
        let mut s = State::default();
        assert!(!s.eco_background);
        s.set_background_eco(true);
        assert!(s.auto_eco);
        assert!(!s.eco_background);
        s.set_background_eco(false);
        assert!(!s.auto_eco);

        assert!(s.playing);
        assert!(state::apply_key(
            &mut s,
            &KeyEvent {
                key: Key::Media(MediaKey::PlayPause),
                mods: Mods::default(),
            },
        ));
        assert!(!s.playing);
        assert!(state::apply_key(
            &mut s,
            &KeyEvent {
                key: Key::Media(MediaKey::Next),
                mods: Mods::default(),
            },
        ));
        assert_eq!(s.active_track, 1);
    }

    #[test]
    fn waveform_scrubber_maps_drag_coordinates_1_to_1_across_bars() {
        let mut rt = make_rt(State::default());
        // Let `on_layout` settle exact dock container width before scrubbing across full span.
        rt.frame(1.0 / 60.0);
        let count = ((rt.state.dock_wave_w - 4.0 + 2.0) / 4.0)
            .floor()
            .clamp(16.0, 240.0) as usize;
        assert!(
            count >= 80,
            "expected full-width dock bars on 1440px, got {count} (w={})",
            rt.state.dock_wave_w
        );
        let (x0, _) = rt.find("dock-wave-b-0").expect("dock-wave-b-0");
        let last_key = format!("dock-wave-b-{}", count - 1);
        let (x_end, y) = rt.find(&last_key).expect("last dock-wave bar");
        let span = x_end - x0;
        assert!(
            span > rt.state.dock_wave_w - 14.0,
            "expected bars to span container width: span={span}, w={}",
            rt.state.dock_wave_w
        );
        for (target_x, expected) in [
            (x0 + span * 0.25, 0.25_f32),
            (x0 + span * 0.50, 0.50),
            (x0 + span * 0.75, 0.75),
        ] {
            rt.pointer_move(target_x, y);
            rt.pointer_down(target_x, y);
            rt.pointer_up(target_x, y);
            rt.frame(1.0 / 60.0);
            assert!(
                (rt.state.progress - expected).abs() < 0.035,
                "expected={expected}, got={}",
                rt.state.progress
            );
        }
    }

    #[test]
    fn quick_pick_plays_recent_track_and_queue_drawer_clips_long_titles() {
        let mut s = State {
            queue_open: true,
            ..State::default()
        };
        let mut recent = s.tracks[0].clone();
        recent.id = 999_001;
        recent.title = "Custom History Track That Must Play Exactly".to_owned();
        s.recent_tracks = vec![recent];
        s.tracks[0].title =
            "Nafe Smallz - Know me better (Louca's Groove Edit) [FREE DOWNLOAD]".to_owned();

        let mut rt = make_rt(s);
        let (close_x, _) = rt.find("queue-close").expect("queue-close");
        assert!(
            close_x > 1100.0 && close_x < 1440.0,
            "queue-close x={close_x}"
        );

        click(&mut rt, "qp-0");
        assert_eq!(rt.state.current_track().id, 999_001);
        // Must NOT pollute Trending (`s.tracks`)!
        assert!(rt.state.tracks.iter().all(|t| t.id != 999_001));
        // With `queue_open` open, `on_layout` narrows `dock_wave_w` and keeps fixed 2px bar / 2px gap.
        rt.frame(1.0 / 60.0);
        let q_count = ((rt.state.dock_wave_w - 4.0 + 2.0) / 4.0)
            .floor()
            .clamp(16.0, 240.0) as usize;
        assert!(rt.find(&format!("dock-wave-b-{}", q_count - 1)).is_some());
        assert!(rt.find(&format!("dock-wave-b-{q_count}")).is_none());
        assert_eq!(
            backend::translate_shelf_tag("More of what you like"),
            "Для вас"
        );
    }

    #[test]
    fn library_row_plays_liked_track_not_trending() {
        let mut s = State {
            route: Route::Library,
            ..State::default()
        };
        let mut liked = s.tracks[2].clone();
        liked.id = 888_002;
        liked.title = "Real Liked Track".to_owned();
        liked.liked = true;
        s.liked_tracks = vec![liked];

        let mut rt = make_rt(s);
        click(&mut rt, "lib-play-0");
        assert_eq!(rt.state.current_track().id, 888_002);
    }

    #[test]
    fn karaoke_opens_from_hero_seeks_and_closes_on_escape() {
        let mut s = State {
            route: Route::Track,
            ..State::default()
        };
        let tid = s.current_track().id;
        let doc = rustcloud_core::parse_lrc(
            "[00:00.00] Мы ловим пульс\n[00:10.00] На частоте\n",
            "lrclib",
            100_000,
        );
        s.tracks[s.active_track].duration_sec = 100;
        s.queue[s.active_queue_idx].duration_sec = 100;
        s.lyrics_track_id = tid;
        s.lyrics = backend::LyricsStatus::Ready(doc);
        s.active_lyric_line = Some(0);
        s.active_lyric_word = Some(1);

        let mut rt = make_rt(s);
        assert!(rt.find("mini-karaoke-ready").is_some());
        click(&mut rt, "mini-lyr-1");
        assert!((rt.state.progress - 0.10).abs() < 0.01);

        click(&mut rt, "karaoke-expand-btn");
        assert!(rt.state.karaoke_open);
        assert!(rt.find("karaoke-overlay").is_some());

        let handled = state::apply_key(
            &mut rt.state,
            &rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::NONE,
            },
        );
        assert!(handled);
        assert!(!rt.state.karaoke_open);
    }
}

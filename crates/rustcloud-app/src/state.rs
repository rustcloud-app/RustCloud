//! Application state, navigation actions, debounced search, and backend event handling.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender};

use rune::{Image, ImageCache, Key, KeyEvent, MediaKey, Mods, SecretInput, TextEdit, Tx};
use rustcloud_api::normalize_soundcloud_url;
use rustcloud_audio::{EqPreset, FFT_BANDS};
use rustcloud_core::{
    ArtistTab, Density, Genre, HeroBgEffect, Route, StreamCodec, WaveMood, WaveformStyle,
};
use rustcloud_theme::BuiltinTheme;

use crate::backend::{
    BackendCmd, BackendEvent, LOCAL_PLAYLIST_ID_BASE, LiveStatus, LyricsStatus, StorageStats,
    UiArtist, UiComment, UiMix, UiPlaylist, UiProfile, UiResolved, UiTrack, demo_ui_comments,
    demo_ui_tracks,
};

const SEARCH_DEBOUNCE_SECS: f64 = 0.28;
const MAX_ARTWORK_CACHE: usize = 220;
const BOOT_INTRO_SECS: f64 = 0.42;
const BOOT_GLIDE_SECS: f64 = 0.52;
const BOOT_HOLD_MAX_SECS: f64 = 15.0;
const MARQUEE_THRESHOLD_CHARS: usize = 22;
const MARQUEE_PX_PER_CHAR: f32 = 7.2;
const MARQUEE_VIEWPORT_PX: f32 = 148.0;
const MARQUEE_SPEED_PX_PER_SEC: f32 = 24.0;

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub message: String,
    pub is_error: bool,
    pub created_at: f64,
    pub expires_at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FeedTab {
    #[default]
    Recommended,
    Following,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LikesTab {
    #[default]
    SoundCloud,
    Local,
    Offline,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Visualizer,
    Lyrics,
    Playback,
    Performance,
    Shortcuts,
    Account,
    Storage,
    #[cfg(any(debug_assertions, feature = "test-harness"))]
    Debug,
}

impl SettingsSection {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Внешний вид",
            Self::Visualizer => "Визуализатор",
            Self::Lyrics => "Текст и караоке",
            Self::Playback => "Воспроизведение и звук",
            Self::Performance => "Производительность и Eco",
            Self::Shortcuts => "Горячие клавиши",
            Self::Account => "Аккаунт",
            Self::Storage => "Кэш и офлайн",
            #[cfg(any(debug_assertions, feature = "test-harness"))]
            Self::Debug => "Отладка",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Настройка темы, стиля поверхностей и плотности списков.",
            Self::Visualizer => "Параметры живой волны внутри плавающего дока.",
            Self::Lyrics => {
                "Локальные движки whisper.cpp и GigaAM v3, кэш синхронизированных текстов."
            }
            Self::Playback => "Предпочитаемый кодек, устройство вывода и 10-полосный эквалайзер.",
            Self::Performance => "Минимум нагрузки на CPU и RAM в фоне и на ноутбуке.",
            Self::Shortcuts => "Быстрое управление плеером, поиском и панелями.",
            Self::Account => "Вход через браузер и управление сессией в Диспетчере Windows.",
            Self::Storage => "Индекс SQLite, LRU-кэш аудио и офлайн-загрузки.",
            #[cfg(any(debug_assertions, feature = "test-harness"))]
            Self::Debug => "Тестирование окон, тостов и состояний (только в debug/test-сборках).",
        }
    }
}

/// Extracts up to 4 real, distinct colors directly from the decoded album cover quadrants
/// (never invents artificial complementary purple/orange hues unrelated to the artwork).
pub fn extract_cover_palette(img: &Image) -> Option<[u32; 4]> {
    let (w, h, rgba) = img.pixels().to_rgba()?;
    if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
        return None;
    }
    let hw = (w / 2).max(1) as usize;
    let hh = (h / 2).max(1) as usize;
    let step = ((w.max(h) / 28).max(1)) as usize;
    let avg_quad = |x0: usize, x1: usize, y0: usize, y1: usize| -> Option<u32> {
        let mut r_sum = 0f64;
        let mut g_sum = 0f64;
        let mut b_sum = 0f64;
        let mut w_sum = 0f64;
        for y in (y0..y1).step_by(step) {
            for x in (x0..x1).step_by(step) {
                let idx = (y * w as usize + x) * 4;
                let (r, g, b, a) = (rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]);
                if a < 180 {
                    continue;
                }
                let rf = r as f64 / 255.0;
                let gf = g as f64 / 255.0;
                let bf = b as f64 / 255.0;
                let max = rf.max(gf).max(bf);
                let min = rf.min(gf).min(bf);
                let sat = if max > 0.001 { (max - min) / max } else { 0.0 };
                let lum = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
                // Ignore pure black/white blown-out edges; gently favor colored pixels over flat grey.
                if !(0.06..=0.94).contains(&lum) {
                    continue;
                }
                let weight = 0.35 + sat * 1.65;
                r_sum += r as f64 * weight;
                g_sum += g as f64 * weight;
                b_sum += b as f64 * weight;
                w_sum += weight;
            }
        }
        if w_sum < 0.1 {
            return None;
        }
        let r = (r_sum / w_sum).round().clamp(0.0, 255.0) as u32;
        let g = (g_sum / w_sum).round().clamp(0.0, 255.0) as u32;
        let b = (b_sum / w_sum).round().clamp(0.0, 255.0) as u32;
        Some((r << 16) | (g << 8) | b)
    };
    let dom = extract_dominant_accent(img).unwrap_or(0x4A5568);
    let q0 = avg_quad(0, hw, 0, hh).unwrap_or(dom);
    let q1 = avg_quad(hw, w as usize, 0, hh).unwrap_or(dom);
    let q2 = avg_quad(0, hw, hh, h as usize).unwrap_or(q0);
    let q3 = avg_quad(hw, w as usize, hh, h as usize).unwrap_or(q1);
    Some([q0, q1, q2, q3])
}

/// Extracts a saturated dominant accent RGB color from decoded RGBA cover pixels.
pub fn extract_dominant_accent(img: &Image) -> Option<u32> {
    let (w, h, rgba) = img.pixels().to_rgba()?;
    if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
        return None;
    }
    let step = ((w.max(h) / 24).max(1)) as usize;
    let mut best_score = -1.0_f32;
    let mut best_hex: Option<u32> = None;
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut count = 0u64;
    for y in (0..h as usize).step_by(step) {
        for x in (0..w as usize).step_by(step) {
            let idx = (y * w as usize + x) * 4;
            let (r, g, b, a) = (rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]);
            if a < 180 {
                continue;
            }
            r_sum += r as u64;
            g_sum += g as u64;
            b_sum += b as u64;
            count += 1;
            let rf = r as f32 / 255.0;
            let gf = g as f32 / 255.0;
            let bf = b as f32 / 255.0;
            let max = rf.max(gf).max(bf);
            let min = rf.min(gf).min(bf);
            let sat = if max > 0.001 { (max - min) / max } else { 0.0 };
            let lum = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
            // Favor vivid mid-luminance hues for glowing Track View aura.
            if (0.14..=0.86).contains(&lum) {
                let score = sat * 1.8 - (lum - 0.45).abs() * 0.6;
                if score > best_score {
                    best_score = score;
                    best_hex = Some(((r as u32) << 16) | ((g as u32) << 8) | (b as u32));
                }
            }
        }
    }
    if best_score > 0.22 {
        return best_hex;
    }
    let r = r_sum.checked_div(count)? as u32;
    let g = g_sum.checked_div(count)? as u32;
    let b = b_sum.checked_div(count)? as u32;
    Some((r << 16) | (g << 8) | b)
}

/// Time-of-day SoundCloud-style Russian greeting for the Home header.
pub fn greeting_text(username: Option<&str>) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Approximate local hour from UTC+3 fallback (good default for RU locale without extra crate).
    let hour = ((secs / 3600) + 3) % 24;
    let base = match hour {
        5..=11 => "Доброе утро",
        12..=17 => "Добрый день",
        18..=22 => "Добрый вечер",
        _ => "Доброй ночи",
    };
    match username.filter(|u| !u.is_empty()) {
        Some(name) => format!("{base}, {name}"),
        None => base.to_owned(),
    }
}

/// Computes ping-pong horizontal scroll offset for long track titles.
pub fn compute_marquee_offset(title: &str, clock_secs: f64, enabled: bool) -> f32 {
    let chars = title.chars().count();
    if !enabled || chars <= MARQUEE_THRESHOLD_CHARS {
        return 0.0;
    }
    let overflow = (chars as f32 * MARQUEE_PX_PER_CHAR - MARQUEE_VIEWPORT_PX).max(0.0);
    if overflow < 4.0 {
        return 0.0;
    }
    let travel_secs = (overflow / MARQUEE_SPEED_PX_PER_SEC) as f64;
    let hold_secs = 1.4_f64;
    let cycle = (hold_secs + travel_secs) * 2.0;
    let t = clock_secs.rem_euclid(cycle);
    if t < hold_secs {
        0.0
    } else if t < hold_secs + travel_secs {
        ((t - hold_secs) as f32 * MARQUEE_SPEED_PX_PER_SEC).min(overflow)
    } else if t < hold_secs * 2.0 + travel_secs {
        overflow
    } else {
        let back = t - (hold_secs * 2.0 + travel_secs);
        (overflow - back as f32 * MARQUEE_SPEED_PX_PER_SEC).max(0.0)
    }
}

/// Maps normalized vertical drag ratio (`0.0` top = `+12 dB`, `1.0` bottom = `-12 dB`)
/// with subtle magnetic detents at `0`, `±6`, and `±12 dB` (inspired by magnetic-slider feel).
pub fn magnetic_eq_gain(ratio: f32) -> f32 {
    let raw = (1.0 - ratio.clamp(0.0, 1.0)) * 24.0 - 12.0;
    for (detent, radius) in [
        (0.0_f32, 0.75_f32),
        (6.0, 0.45),
        (-6.0, 0.45),
        (12.0, 0.45),
        (-12.0, 0.45),
    ] {
        if (raw - detent).abs() <= radius {
            return detent;
        }
    }
    (raw * 10.0).round() / 10.0
}

/// Integer-GB magnetic slider (`2, 4, 6, 8` ГБ) with smooth drag and gentle detent pull.
pub fn magnetic_storage_limit_gb(ratio: f32) -> f32 {
    let raw = 2.0 + ratio.clamp(0.0, 1.0) * 6.0;
    for detent in [2.0_f32, 4.0, 6.0, 8.0] {
        if (raw - detent).abs() <= 0.25 {
            return detent;
        }
    }
    raw.round().clamp(2.0, 8.0)
}

/// Monotonic wall-clock seconds for drag-velocity math (independent of `poll`'s cached `clock_secs`).
pub fn mono_secs() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Per-carousel GPU scroll drag state (native `scroll_x` + inertia coasting via `scroll_to_with_hand`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CarouselDrag {
    pub scroll_x: f32,
    pub max_scroll: f32,
    pub start_x: f32,
    pub start_scroll: f32,
    pub last_x: f32,
    pub last_t: f64,
    pub vel_x: f32,
}

impl CarouselDrag {
    pub fn on_down(&mut self, x: f32, now_secs: f64) {
        self.start_x = x;
        self.start_scroll = self.scroll_x;
        self.last_x = x;
        self.last_t = now_secs;
        self.vel_x = 0.0;
    }

    pub fn on_move(&mut self, x: f32, now_secs: f64) -> f32 {
        let dt = (now_secs - self.last_t).max(0.004) as f32;
        let inst_v = (x - self.last_x) / dt;
        // Smooth EMA velocity filter so mouse polling jitter never causes wild flings.
        self.vel_x = (self.vel_x * 0.55 + inst_v * 0.45).clamp(-3600.0, 3600.0);
        self.last_x = x;
        self.last_t = now_secs;
        let target = (self.start_scroll - (x - self.start_x)).clamp(0.0, self.max_scroll);
        self.scroll_x = target;
        target
    }

    /// Active horizontal drag velocity (`px/s`), zeroed if the pointer paused > 90ms.
    pub fn release_vel(&self, now_secs: f64) -> f32 {
        if now_secs - self.last_t > 0.09 {
            0.0
        } else {
            self.vel_x
        }
    }

    /// Returns `Some(target_scroll_x)` for inertia glide, or `None` when the interaction was a click.
    pub fn on_up(&mut self, x: f32, now_secs: f64, cancelled: bool) -> Option<(bool, f32)> {
        if cancelled {
            self.vel_x = 0.0;
            return None;
        }
        let dx = x - self.start_x;
        if dx.abs() < 6.0 {
            self.vel_x = 0.0;
            return Some((true, self.start_scroll + x));
        }
        let v = self.release_vel(now_secs);
        let cur = (self.start_scroll - dx).clamp(0.0, self.max_scroll);
        let projected = (cur - v * 0.24).clamp(0.0, self.max_scroll);
        self.vel_x = 0.0;
        Some((false, projected))
    }
}

pub fn retention_label(idx: usize) -> &'static str {
    match idx {
        0 => "3 дня",
        1 => "1 неделя",
        2 => "1 месяц",
        _ => "Бессрочно",
    }
}

pub fn format_bytes_ru(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * MB;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} ГБ", b / GB)
    } else if b >= MB {
        format!("{:.0} МБ", b / MB)
    } else if bytes >= 1024 {
        format!("{:.0} КБ", b / 1024.0)
    } else {
        format!("{bytes} Б")
    }
}

/// Magnetic detent snapper for `0..=3` retention indices.
pub fn magnetic_retention_idx(ratio: f32) -> usize {
    (ratio.clamp(0.0, 1.0) * 3.0).round() as usize
}

pub struct State {
    pub route: Route,
    pub nav_history: Vec<Route>,
    pub nav_index: usize,
    pub theme: BuiltinTheme,
    pub sidebar_collapsed: bool,
    pub playing: bool,
    pub progress: f32,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: bool,
    pub tracks: Vec<UiTrack>,
    pub queue: Vec<UiTrack>,
    pub active_queue_idx: usize,
    pub audio_loaded_id: u64,
    pub active_mix: Option<UiMix>,
    pub active_artist: Option<UiArtist>,
    pub artist_tab: ArtistTab,
    pub resolved_item: Option<UiResolved>,
    pub resolve_error: Option<String>,
    pub resolve_loading: bool,
    pub wave_mood: WaveMood,
    pub wave_active: bool,
    pub profile: Option<UiProfile>,
    pub recent_tracks: Vec<UiTrack>,
    pub home_mixes: Vec<UiMix>,
    pub related_tracks: Vec<UiTrack>,
    pub feed_tracks: Vec<UiTrack>,
    pub liked_tracks: Vec<UiTrack>,
    pub followed_artist_ids: HashSet<u64>,
    pub playlists: Vec<UiPlaylist>,
    pub search_results: Vec<UiTrack>,
    pub search_artists: Vec<UiArtist>,
    pub search_playlists: Vec<UiPlaylist>,
    pub search_loading: bool,
    pub create_pl_open: bool,
    pub add_pl_track: Option<UiTrack>,
    pub pl_title_input: TextEdit,
    pub pl_desc_input: TextEdit,
    pub pl_error: Option<String>,
    pub audio_dropdown_open: bool,
    pub storage_stats: StorageStats,
    pub storage_chk_covers: bool,
    pub storage_chk_offline: bool,
    pub storage_limit_gb: f32,
    pub storage_retention_idx: usize,
    pub storage_drag_key: Option<&'static str>,
    pub active_comment_idx: Option<usize>,
    pub comment_next_idx: Option<usize>,
    pub comment_shown_at: f64,
    pub comment_exit_at: Option<f64>,
    pub comment_opacity: f32,
    pub comment_slide_y: f32,
    pub comment_lane_open: bool,
    pub comment_scroll_offset: f32,
    pub comment_seen_ids: HashSet<usize>,
    pub comment_track_id: u64,
    pub comment_last_pos_sec: Option<u32>,
    pub mix_carousel: CarouselDrag,
    pub rel_carousel: CarouselDrag,
    pub artwork_cache: HashMap<String, Image>,
    pub artwork_order: VecDeque<String>,
    pub in_flight_artwork: HashSet<String>,
    pub failed_artwork: HashSet<String>,
    pub disliked_ids: HashSet<u64>,
    pub image_cache: Option<ImageCache>,
    pub comments: Vec<UiComment>,
    pub active_waveform: Option<Vec<f32>>,
    pub live_fft: Option<[f32; FFT_BANDS]>,
    pub bass_energy: f32,
    pub scrubbing: bool,
    pub seek_lock_until: f64,
    pub dominant_accent_url: Option<String>,
    pub cover_palette: [u32; 4],
    pub boot_done: bool,
    pub boot_ticks_seen: u8,
    pub boot_start_secs: Option<f64>,
    pub boot_release_secs: Option<f64>,
    pub boot_echo_secs: f32,
    pub boot_progress: f32,
    pub boot_size: (f32, f32),
    pub output_devices: Vec<String>,
    pub output_device: Option<String>,
    pub active_track: usize,
    pub genre: Genre,
    pub waveform: WaveformStyle,
    pub eq_preset: EqPreset,
    pub eq_gains: [f32; 10],
    pub eq_drag_band: Option<usize>,
    pub eq_drag_origin: f32,
    pub density: Density,
    pub codec: StreamCodec,
    pub normalize_loudness: bool,
    pub dynamic_accent: bool,
    pub hero_bg_effect: HeroBgEffect,
    pub media_keys: bool,
    pub eco_background: bool,
    pub auto_eco: bool,
    pub dock_wave_w: f32,
    pub queue_open: bool,
    pub karaoke_open: bool,
    pub lyrics_track_id: u64,
    pub lyrics: LyricsStatus,
    pub active_lyric_line: Option<usize>,
    pub active_lyric_word: Option<usize>,
    pub lyrics_editing: bool,
    pub lyrics_edit_idx: Option<usize>,
    pub lyrics_edit_input: TextEdit,
    pub lyrics_edit_time_input: TextEdit,
    pub lyrics_edit_snapshot: Option<rustcloud_core::LyricsDoc>,
    pub lyrics_undo_stack: Vec<rustcloud_core::LyricsDoc>,
    pub lyrics_redo_stack: Vec<rustcloud_core::LyricsDoc>,
    pub resume_positions: std::collections::HashMap<u64, f32>,
    pub likes_tab: LikesTab,
    pub local_liked_tracks: Vec<UiTrack>,
    pub offline_tracks: Vec<UiTrack>,
    pub history_tracks: Vec<UiTrack>,
    pub offline_list: Vec<(u64, String, String, u64)>,
    pub whisper_installed: bool,
    pub whisper_downloading: bool,
    pub whisper_dl_progress: f32,
    pub whisper_status_note: Option<String>,
    /// Whisper language index: 0 = auto, 1 = ru, 2 = en.
    pub whisper_lang: u8,
    /// Whisper model index: 0 = Base (~142 MB), 1 = Small (~466 MB), 2 = Turbo (~547 MB).
    pub whisper_model: u8,
    /// Default ASR engine: false = Whisper, true = GigaAM v3 (Russian).
    pub asr_engine_gigaam: bool,
    pub gigaam_installed: bool,
    pub gigaam_downloading: bool,
    pub gigaam_dl_progress: f32,
    pub gigaam_status_note: Option<String>,
    pub use_vocal_sep: bool,
    pub vocal_sep_installed: bool,
    pub vocal_sep_downloading: bool,
    pub vocal_sep_progress: f32,
    pub vocal_sep_note: Option<String>,
    pub update_info: Option<crate::backend::UpdateInfo>,
    pub update_modal_open: bool,
    pub update_minimized: bool,
    pub update_downloading: bool,
    pub update_progress: f32,
    pub update_ready_path: Option<std::path::PathBuf>,
    pub update_status_note: Option<String>,
    pub last_smtc_sig: (u64, bool),
    pub pending_resume_seek: Option<(u64, f32)>,
    /// Temporary per-run override dropdown next to "Распознать" (never mutates Settings defaults).
    pub lyrics_run_menu_open: bool,
    pub lyrics_run_model: Option<u8>,
    pub lyrics_run_lang: Option<u8>,
    /// Lookup exact `track_id.lrc` files in `rustcloud-app/lyrics` before falling back to lrclib.net.
    pub community_lrc_sync: bool,
    /// Supporter/founder/contributor roles loaded from `rustcloud-app/roles` (24h SQLite cache).
    pub roles: std::collections::HashMap<u64, String>,
    /// Accumulated dynamic background phase so pausing freezes the exact visual frame.
    pub hero_bg_phase_secs: f32,
    pub palette_open: bool,
    pub auth_modal_open: bool,
    pub settings_section: SettingsSection,
    pub marquee_offset: f32,
    pub search_input: TextEdit,
    pub oauth_input: SecretInput,
    pub auth_user: Option<String>,
    pub auth_error: Option<String>,
    pub live_status: LiveStatus,
    pub pending_search: Option<(String, f64)>,
    pub search_req_id: u64,
    pub trending_req_id: u64,
    pub details_req_id: u64,
    pub artist_req_id: u64,
    pub resolve_req_id: u64,
    pub clock_secs: f64,
    pub toasts: Vec<ToastItem>,
    pub onboarding_checked: bool,
    pub onboarding_step: u8,
    pub auth_step: u8,
    pub feed_tab: FeedTab,
    pub feed_cursor: usize,
    pub feed_rec_tracks: Vec<UiTrack>,
    pub feed_rec_req_id: u64,
    pub feed_rec_loading: bool,
    pub feed_seed_idx: usize,
    pub feed_skipped_ids: HashSet<u64>,
    pub feed_preview_track_id: u64,
    pub feed_preview_playing: bool,
    pub feed_preview_pos_sec: f32,
    pub feed_preview_dur_sec: f32,
    pub feed_preview_start_ratio: f32,
    pub feed_preview_end_ratio: f32,
    pub feed_preview_waveform: Option<Vec<f32>>,
    pub feed_comments: Vec<UiComment>,
    pub feed_prev_card: Option<UiTrack>,
    pub feed_anim_dir: i8,
    pub feed_anim_started_at: f64,
    pub feed_last_wheel_at: f64,
    pub feed_live_fft: Option<[f32; rustcloud_audio::FFT_BANDS]>,
    pub feed_wave_w: f32,
    pub feed_stage_h: f32,
    pub feed_preview_active: bool,
    pub feed_card_palettes: HashMap<String, [u32; 4]>,
    pub trends_loading: bool,
    pub debug_simulate_no_auth_exe: bool,
    pub cmd_tx: Option<Sender<BackendCmd>>,
    pub evt_rx: Option<Receiver<BackendEvent>>,
    pub deferred_events: Vec<BackendEvent>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            route: Route::Home,
            nav_history: vec![Route::Home],
            nav_index: 0,
            theme: BuiltinTheme::SoundCloudDark,
            sidebar_collapsed: false,
            playing: true,
            progress: 96.0 / 258.0,
            volume: 0.78,
            shuffle: false,
            repeat: false,
            tracks: demo_ui_tracks(),
            queue: demo_ui_tracks(),
            active_queue_idx: 0,
            audio_loaded_id: 0,
            active_mix: None,
            active_artist: None,
            artist_tab: ArtistTab::Tracks,
            resolved_item: None,
            resolve_error: None,
            resolve_loading: false,
            wave_mood: WaveMood::MyWave,
            wave_active: false,
            profile: None,
            recent_tracks: Vec::new(),
            home_mixes: Vec::new(),
            related_tracks: Vec::new(),
            feed_tracks: Vec::new(),
            liked_tracks: Vec::new(),
            followed_artist_ids: HashSet::new(),
            playlists: Vec::new(),
            search_results: Vec::new(),
            search_artists: Vec::new(),
            search_playlists: Vec::new(),
            search_loading: false,
            create_pl_open: false,
            add_pl_track: None,
            pl_title_input: TextEdit::default(),
            pl_desc_input: TextEdit::default(),
            pl_error: None,
            audio_dropdown_open: false,
            storage_stats: StorageStats::default(),
            storage_chk_covers: true,
            storage_chk_offline: false,
            storage_limit_gb: 2.0,
            storage_retention_idx: 2,
            storage_drag_key: None,
            active_comment_idx: None,
            comment_next_idx: None,
            comment_shown_at: 0.0,
            comment_exit_at: None,
            comment_opacity: 0.0,
            comment_slide_y: 0.0,
            comment_lane_open: false,
            comment_scroll_offset: 0.0,
            comment_seen_ids: HashSet::new(),
            comment_track_id: 0,
            comment_last_pos_sec: None,
            mix_carousel: CarouselDrag::default(),
            rel_carousel: CarouselDrag::default(),
            artwork_cache: HashMap::new(),
            artwork_order: VecDeque::new(),
            in_flight_artwork: HashSet::new(),
            failed_artwork: HashSet::new(),
            disliked_ids: HashSet::new(),
            image_cache: None,
            comments: demo_ui_comments(),
            active_waveform: None,
            live_fft: None,
            bass_energy: 0.0,
            scrubbing: false,
            seek_lock_until: 0.0,
            dominant_accent_url: None,
            cover_palette: [0x9E3608, 0x6E2C12, 0x4A2616, 0x8C3D18],
            boot_done: true,
            boot_ticks_seen: 0,
            boot_start_secs: None,
            boot_release_secs: None,
            boot_echo_secs: 0.0,
            boot_progress: 1.0,
            boot_size: (1440.0, 866.0),
            output_devices: Vec::new(),
            output_device: None,
            active_track: 0,
            genre: Genre::All,
            waveform: WaveformStyle::Pulse,
            eq_preset: EqPreset::Flat,
            eq_gains: [0.0; 10],
            eq_drag_band: None,
            eq_drag_origin: 0.0,
            density: Density::Default,
            codec: StreamCodec::Opus,
            normalize_loudness: true,
            dynamic_accent: true,
            hero_bg_effect: HeroBgEffect::Aurora,
            media_keys: true,
            eco_background: false,
            auto_eco: false,
            dock_wave_w: 0.0,
            queue_open: false,
            karaoke_open: false,
            lyrics_track_id: 0,
            lyrics: LyricsStatus::Idle,
            active_lyric_line: None,
            active_lyric_word: None,
            lyrics_editing: false,
            lyrics_edit_idx: None,
            lyrics_edit_input: TextEdit::default(),
            lyrics_edit_time_input: TextEdit::default(),
            lyrics_edit_snapshot: None,
            lyrics_undo_stack: Vec::new(),
            lyrics_redo_stack: Vec::new(),
            resume_positions: std::collections::HashMap::new(),
            likes_tab: LikesTab::SoundCloud,
            local_liked_tracks: Vec::new(),
            offline_tracks: Vec::new(),
            history_tracks: Vec::new(),
            offline_list: Vec::new(),
            whisper_installed: false,
            whisper_downloading: false,
            whisper_dl_progress: 0.0,
            whisper_status_note: None,
            whisper_lang: 0,
            whisper_model: 0,
            asr_engine_gigaam: false,
            gigaam_installed: false,
            gigaam_downloading: false,
            gigaam_dl_progress: 0.0,
            gigaam_status_note: None,
            use_vocal_sep: false,
            vocal_sep_installed: false,
            vocal_sep_downloading: false,
            vocal_sep_progress: 0.0,
            vocal_sep_note: None,
            update_info: None,
            update_modal_open: false,
            update_minimized: false,
            update_downloading: false,
            update_progress: 0.0,
            update_ready_path: None,
            update_status_note: None,
            last_smtc_sig: (0, false),
            pending_resume_seek: None,
            lyrics_run_menu_open: false,
            lyrics_run_model: None,
            lyrics_run_lang: None,
            community_lrc_sync: true,
            roles: std::collections::HashMap::new(),
            hero_bg_phase_secs: 0.0,
            palette_open: false,
            auth_modal_open: false,
            settings_section: SettingsSection::Appearance,
            marquee_offset: 0.0,
            search_input: TextEdit::default(),
            oauth_input: SecretInput::new("").single_line(),
            auth_user: None,
            auth_error: None,
            live_status: LiveStatus::OfflineDemo,
            pending_search: None,
            search_req_id: 0,
            trending_req_id: 0,
            details_req_id: 0,
            artist_req_id: 0,
            resolve_req_id: 0,
            clock_secs: 0.0,
            toasts: Vec::new(),
            onboarding_checked: false,
            onboarding_step: 0,
            auth_step: 0,
            feed_tab: FeedTab::Recommended,
            feed_cursor: 0,
            feed_rec_tracks: Vec::new(),
            feed_rec_req_id: 0,
            feed_rec_loading: false,
            feed_seed_idx: 0,
            feed_skipped_ids: HashSet::new(),
            feed_preview_track_id: 0,
            feed_preview_playing: false,
            feed_preview_pos_sec: 0.0,
            feed_preview_dur_sec: 0.0,
            feed_preview_start_ratio: 0.45,
            feed_preview_end_ratio: 0.65,
            feed_preview_waveform: None,
            feed_comments: Vec::new(),
            feed_prev_card: None,
            feed_anim_dir: 1,
            feed_anim_started_at: 0.0,
            feed_last_wheel_at: 0.0,
            feed_live_fft: None,
            feed_wave_w: 0.0,
            feed_stage_h: 0.0,
            feed_preview_active: false,
            feed_card_palettes: HashMap::new(),
            trends_loading: false,
            debug_simulate_no_auth_exe: false,
            cmd_tx: None,
            evt_rx: None,
            deferred_events: Vec::new(),
        }
    }
}

impl State {
    pub fn send_cmd(&self, cmd: BackendCmd) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }

    pub fn current_track(&self) -> &UiTrack {
        if !self.queue.is_empty() {
            let idx = self.active_queue_idx.min(self.queue.len() - 1);
            return &self.queue[idx];
        }
        let idx = self.active_track.min(self.tracks.len().saturating_sub(1));
        &self.tracks[idx]
    }

    pub fn open_mix(&mut self, mix: UiMix) {
        self.active_mix = Some(mix);
        self.navigate(Route::Playlist);
    }

    pub fn open_artist(&mut self, user_id: u64, name_hint: &str) {
        self.artist_tab = ArtistTab::Tracks;
        let same_artist = self.active_artist.as_ref().is_some_and(|a| a.id == user_id);
        if !same_artist {
            self.active_artist = Some(UiArtist {
                id: user_id,
                username: name_hint.to_owned(),
                accent_hex: 0xFF5500,
                loading: self.cmd_tx.is_some(),
                ..Default::default()
            });
        }
        self.artist_req_id = self.artist_req_id.wrapping_add(1);
        let req_id = self.artist_req_id;
        self.send_cmd(BackendCmd::LoadArtist { req_id, user_id });
        self.navigate(Route::Artist);
    }

    pub fn open_resolved(&mut self) {
        let Some(item) = self.resolved_item.clone() else {
            return;
        };
        self.palette_open = false;
        match item {
            UiResolved::Track(tr) => {
                self.play_track_obj(*tr, true);
            }
            UiResolved::Artist(art) => {
                let id = art.id;
                let name = art.username.clone();
                let av = art.avatar_url.clone();
                self.artist_tab = ArtistTab::Tracks;
                self.active_artist = Some(*art);
                self.queue_artwork_url(av.as_deref());
                if id > 0 {
                    self.artist_req_id = self.artist_req_id.wrapping_add(1);
                    let req_id = self.artist_req_id;
                    self.send_cmd(BackendCmd::LoadArtist {
                        req_id,
                        user_id: id,
                    });
                    if let Some(ref mut a) = self.active_artist {
                        a.loading = self.cmd_tx.is_some();
                    }
                } else {
                    self.open_artist(id, &name);
                    return;
                }
                self.navigate(Route::Artist);
            }
            UiResolved::Playlist(mix) => {
                let tracks = mix.tracks.clone();
                let art = mix.artwork_url.clone();
                self.active_mix = Some(*mix);
                self.queue_artwork_for_tracks(&tracks);
                self.queue_artwork_url(art.as_deref());
                self.navigate(Route::Playlist);
            }
        }
    }

    pub fn start_wave(&mut self, mood: WaveMood) {
        self.wave_mood = mood;
        self.wave_active = true;
        let seed_track_id = self
            .recent_tracks
            .first()
            .or_else(|| self.liked_tracks.first())
            .map(|t| t.id)
            .or_else(|| Some(self.current_track().id));
        self.send_cmd(BackendCmd::StartWave {
            mood,
            seed_track_id,
        });
    }

    pub fn toggle_wave_hero(&mut self) {
        if self.wave_active {
            self.toggle_playing();
        } else {
            self.start_wave(self.wave_mood);
        }
    }

    /// Plays an explicit track, refreshing upcoming «Далее» tracks to match its sound/genre!
    pub fn play_track_obj(&mut self, picked: UiTrack, open_stage: bool) {
        self.wave_active = false;
        let in_queue = self.queue.iter().position(|t| t.id == picked.id);
        let picked_id = picked.id;
        if let Some(pos) = in_queue {
            // Always refresh the queued entry with the newly clicked copy so stale/stub metadata never sticks.
            if picked.transcoding_url.is_some() || self.queue[pos].transcoding_url.is_none() {
                self.queue[pos] = picked.clone();
            }
            self.active_queue_idx = pos;
        } else {
            self.queue.insert(0, picked.clone());
            self.active_queue_idx = 0;
        }
        if let Some(tpos) = self.tracks.iter().position(|t| t.id == picked.id) {
            self.active_track = tpos;
        }
        self.start_active_queue_track(open_stage);
        // Adapt «Далее» smoothly to the newly picked track when switching outside the current queue.
        if in_queue.is_none() && self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::RefreshQueueFromSeed {
                track_id: picked_id,
            });
        }
    }

    /// Replaces the active playback queue with an ordered mix/playlist so Next/EOF stays inside it.
    pub fn play_list(&mut self, list: Vec<UiTrack>, start_idx: usize, open_stage: bool) {
        if list.is_empty() {
            return;
        }
        self.wave_active = false;
        let clamped = start_idx.min(list.len() - 1);
        let picked_id = list[clamped].id;
        self.queue = list.clone();
        self.active_queue_idx = clamped;
        if let Some(tpos) = self.tracks.iter().position(|t| t.id == picked_id) {
            self.active_track = tpos;
        }
        self.queue_artwork_for_tracks(&list);
        self.start_active_queue_track(open_stage);
    }

    fn start_active_queue_track(&mut self, open_stage: bool) {
        if self.queue.is_empty() {
            return;
        }
        // Save resume position if leaving a long mix/podcast (> 15 min).
        let prev = self.current_track();
        if prev.duration_sec > 900 && (0.02..0.97).contains(&self.progress) {
            self.resume_positions.insert(prev.id, self.progress);
            if self.cmd_tx.is_some() {
                self.send_cmd(BackendCmd::SaveResumePositions(
                    self.resume_positions.clone(),
                ));
            }
        }
        self.active_queue_idx = self.active_queue_idx.min(self.queue.len() - 1);
        self.playing = true;
        self.progress = 0.0;
        self.active_waveform = None;
        if self.cmd_tx.is_some() {
            self.comments.clear();
        }
        let tr = self.queue[self.active_queue_idx].clone();
        self.audio_loaded_id = tr.id;
        self.push_history(tr.clone());
        let (track_id, waveform_url) = (tr.id, tr.waveform_url.clone());
        let (transcoding_url, ext, is_hls, duration_sec) = (
            tr.transcoding_url.clone(),
            tr.transcoding_ext
                .clone()
                .unwrap_or_else(|| "mp3".to_owned()),
            tr.is_hls,
            tr.duration_sec,
        );
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::PlayTrack {
                track_id,
                transcoding_url,
                ext,
                is_hls,
                duration_sec,
            });
            if duration_sec > 900
                && let Some(&saved) = self.resume_positions.get(&track_id)
                && (0.02..0.95).contains(&saved)
            {
                self.pending_resume_seek = Some((track_id, saved));
                self.progress = saved;
            } else {
                self.pending_resume_seek = None;
            }
            self.details_req_id = self.details_req_id.wrapping_add(1);
            let req_id = self.details_req_id;
            self.send_cmd(BackendCmd::LoadTrackDetails {
                req_id,
                track_id,
                waveform_url,
            });
            self.fetch_lyrics_for_current();
            // Low-RAM prefetch of ONLY the beginning (init + first 2 HLS chunks) of the next 2 tracks.
            for offset in 1..=2 {
                if let Some(next) = self.queue.get(self.active_queue_idx + offset)
                    && next.is_hls
                {
                    self.send_cmd(BackendCmd::PrefetchHead {
                        track_id: next.id,
                        transcoding_url: next.transcoding_url.clone(),
                        ext: next
                            .transcoding_ext
                            .clone()
                            .unwrap_or_else(|| "mp4".to_owned()),
                        is_hls: true,
                    });
                }
            }
        }
        if open_stage {
            self.navigate(Route::Track);
        }
    }

    pub fn artwork_for(&self, url: Option<&str>) -> Option<&Image> {
        let key = url?;
        let img = self.artwork_cache.get(key)?;
        img.size().map(|_| img)
    }

    fn queue_artwork_url(&mut self, url: Option<&str>) {
        if self.cmd_tx.is_none() {
            return;
        }
        let Some(url) = url else {
            return;
        };
        if url.is_empty()
            || !url.starts_with("https://")
            || self.artwork_cache.contains_key(url)
            || self.failed_artwork.contains(url)
            || !self.in_flight_artwork.insert(url.to_owned())
        {
            return;
        }
        self.send_cmd(BackendCmd::LoadArtwork {
            url: url.to_owned(),
        });
    }

    fn collect_protected_artwork(&self) -> HashSet<String> {
        let mut keep = HashSet::new();
        if let Some(u) = self.current_track().artwork_url.as_ref() {
            keep.insert(u.clone());
        }
        if let Some(ref prof) = self.profile {
            if let Some(ref u) = prof.avatar_url {
                keep.insert(u.clone());
            }
            if let Some(ref u) = prof.banner_url {
                keep.insert(u.clone());
            }
        }
        for u in self
            .recent_tracks
            .iter()
            .take(8)
            .chain(self.related_tracks.iter().take(16))
            .chain(self.tracks.iter().take(24))
            .chain(self.feed_tracks.iter().take(24))
            .chain(self.liked_tracks.iter().take(24))
            .chain(self.search_results.iter().take(12))
            .chain(self.queue.iter().take(24))
            .filter_map(|t| t.artwork_url.as_ref())
        {
            keep.insert(u.clone());
        }
        for pl in self
            .playlists
            .iter()
            .take(12)
            .chain(self.search_playlists.iter().take(6))
        {
            if let Some(ref u) = pl.artwork_url {
                keep.insert(u.clone());
            }
        }
        for a in self.search_artists.iter().take(6) {
            if let Some(ref u) = a.avatar_url {
                keep.insert(u.clone());
            }
        }
        for c in self.comments.iter().take(24) {
            if let Some(ref u) = c.avatar_url {
                keep.insert(u.clone());
            }
        }
        for m in self.home_mixes.iter().take(8) {
            if let Some(ref u) = m.artwork_url {
                keep.insert(u.clone());
            }
        }
        for pl in self.playlists.iter().take(16) {
            if let Some(ref u) = pl.artwork_url {
                keep.insert(u.clone());
            }
        }
        if let Some(ref mix) = self.active_mix {
            if let Some(ref u) = mix.artwork_url {
                keep.insert(u.clone());
            }
            for u in mix
                .tracks
                .iter()
                .take(40)
                .filter_map(|t| t.artwork_url.as_ref())
            {
                keep.insert(u.clone());
            }
        }
        if let Some(ref art) = self.active_artist {
            if let Some(ref u) = art.avatar_url {
                keep.insert(u.clone());
            }
            for u in art
                .tracks
                .iter()
                .take(12)
                .chain(art.popular_tracks.iter().take(12))
                .filter_map(|t| t.artwork_url.as_ref())
            {
                keep.insert(u.clone());
            }
            for pl in art.playlists.iter().take(12) {
                if let Some(ref u) = pl.artwork_url {
                    keep.insert(u.clone());
                }
            }
        }
        if let Some(ref res) = self.resolved_item {
            let u = match res {
                UiResolved::Track(t) => t.artwork_url.as_ref(),
                UiResolved::Artist(a) => a.avatar_url.as_ref(),
                UiResolved::Playlist(m) => m.artwork_url.as_ref(),
            };
            if let Some(url) = u {
                keep.insert(url.clone());
            }
        }
        keep
    }

    fn queue_artwork_for_tracks(&mut self, tracks: &[UiTrack]) {
        let urls: Vec<String> = tracks
            .iter()
            .take(24)
            .filter_map(|t| t.artwork_url.clone())
            .collect();
        for url in urls {
            self.queue_artwork_url(Some(&url));
        }
    }

    pub fn is_liked(&self, idx: usize) -> bool {
        self.tracks.get(idx).is_some_and(|t| t.liked)
    }

    pub fn is_disliked(&self, track_id: u64) -> bool {
        self.disliked_ids.contains(&track_id)
    }

    pub fn toggle_like_id(&mut self, track_id: u64) {
        let mut target_track: Option<UiTrack> = None;
        let mut new_liked = false;
        for list in [
            &mut self.tracks,
            &mut self.queue,
            &mut self.recent_tracks,
            &mut self.related_tracks,
            &mut self.feed_tracks,
            &mut self.feed_rec_tracks,
            &mut self.search_results,
        ] {
            if let Some(tr) = list.iter_mut().find(|t| t.id == track_id) {
                if target_track.is_none() {
                    new_liked = !tr.liked;
                    target_track = Some(tr.clone());
                }
                tr.liked = new_liked;
            }
        }
        if let Some(ref mut mix) = self.active_mix
            && let Some(tr) = mix.tracks.iter_mut().find(|t| t.id == track_id)
        {
            if target_track.is_none() {
                new_liked = !tr.liked;
                target_track = Some(tr.clone());
            }
            tr.liked = new_liked;
        }
        if target_track.is_none()
            && let Some(tr) = self.liked_tracks.iter().find(|t| t.id == track_id)
        {
            new_liked = false;
            target_track = Some(tr.clone());
        }
        if target_track.is_none()
            && let Some(tr) = self.local_liked_tracks.iter().find(|t| t.id == track_id)
        {
            new_liked = false;
            target_track = Some(tr.clone());
        }
        if target_track.is_none()
            && let Some(tr) = self.history_tracks.iter().find(|t| t.id == track_id)
        {
            new_liked = !tr.liked;
            target_track = Some(tr.clone());
        }
        if target_track.is_none()
            && let Some(tr) = self.offline_tracks.iter().find(|t| t.id == track_id)
        {
            new_liked = !tr.liked;
            target_track = Some(tr.clone());
        }
        if let Some(mut track) = target_track {
            track.liked = new_liked;
            for t in self
                .history_tracks
                .iter_mut()
                .chain(self.offline_tracks.iter_mut())
                .filter(|t| t.id == track_id)
            {
                t.liked = new_liked;
            }
            // Route likes cleanly: authenticated sessions update SoundCloud likes; guests update Local likes.
            // Unliking always clears the track from Local likes as well so fallback likes cannot get stuck.
            let target_list = if self.auth_user.is_some() {
                if !new_liked {
                    self.local_liked_tracks.retain(|t| t.id != track_id);
                }
                &mut self.liked_tracks
            } else {
                &mut self.local_liked_tracks
            };
            if new_liked {
                self.disliked_ids.remove(&track_id);
                if !target_list.iter().any(|t| t.id == track_id) {
                    target_list.insert(0, track.clone());
                }
            } else {
                target_list.retain(|t| t.id != track_id);
            }
            self.send_cmd(BackendCmd::SetLiked {
                track: Box::new(track),
                liked: new_liked,
            });
        }
    }

    /// Marks/unmarks a track as disliked, persists locally, filters recommendations, and skips if playing.
    pub fn toggle_dislike(&mut self, track_id: u64) {
        let added = if self.disliked_ids.contains(&track_id) {
            self.disliked_ids.remove(&track_id);
            false
        } else {
            self.disliked_ids.insert(track_id);
            true
        };
        let mut sorted: Vec<u64> = self.disliked_ids.iter().copied().collect();
        sorted.sort_unstable();
        self.send_cmd(BackendCmd::SaveDisliked(sorted));
        if added {
            for list in [&mut self.tracks, &mut self.queue] {
                if let Some(tr) = list.iter_mut().find(|t| t.id == track_id) {
                    tr.liked = false;
                }
            }
            self.related_tracks.retain(|t| t.id != track_id);
            if self.current_track().id == track_id {
                self.step_track(1);
            }
        }
    }

    pub fn toggle_offline_current(&mut self) {
        if self.tracks.is_empty() {
            return;
        }
        let tr = self.current_track().clone();
        self.send_cmd(BackendCmd::ToggleOffline(Box::new(tr)));
    }

    /// Toggles temporary background Eco mode (tray/minimized) without altering saved preference.
    pub fn set_background_eco(&mut self, hidden: bool) {
        self.auto_eco = hidden;
        if hidden {
            self.live_fft = None;
        }
        self.send_cmd(BackendCmd::SetRuntimeEco(
            self.eco_background || self.auto_eco,
        ));
    }

    pub fn navigate(&mut self, next: Route) {
        let prev = self.route;
        if self.route != next {
            if self.nav_history.is_empty() {
                self.nav_history.push(self.route);
                self.nav_index = 0;
            }
            self.nav_history.truncate(self.nav_index + 1);
            self.nav_history.push(next);
            self.nav_index = self.nav_history.len() - 1;
            self.route = next;
        }
        if prev == Route::Feed && next != Route::Feed {
            self.stop_feed_preview();
        }
        if next == Route::Feed && prev != Route::Feed {
            self.on_enter_feed();
        }
        if next == Route::Track {
            self.fetch_lyrics_for_current();
        }
        self.palette_open = false;
    }

    pub fn can_go_back(&self) -> bool {
        self.nav_index > 0 && !self.nav_history.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        self.nav_index + 1 < self.nav_history.len()
    }

    pub fn go_back(&mut self) -> bool {
        if !self.can_go_back() {
            return false;
        }
        let prev = self.route;
        self.nav_index -= 1;
        let next = self.nav_history[self.nav_index];
        self.route = next;
        self.palette_open = false;
        if prev == Route::Feed && next != Route::Feed {
            self.stop_feed_preview();
        } else if next == Route::Feed && prev != Route::Feed {
            self.on_enter_feed();
        }
        true
    }

    pub fn go_forward(&mut self) -> bool {
        if !self.can_go_forward() {
            return false;
        }
        let prev = self.route;
        self.nav_index += 1;
        let next = self.nav_history[self.nav_index];
        self.route = next;
        self.palette_open = false;
        if prev == Route::Feed && next != Route::Feed {
            self.stop_feed_preview();
        } else if next == Route::Feed && prev != Route::Feed {
            self.on_enter_feed();
        }
        true
    }

    pub fn play_track(&mut self, idx: usize, open_stage: bool) {
        if self.tracks.is_empty() {
            return;
        }
        self.active_track = idx.min(self.tracks.len() - 1);
        let picked = self.tracks[self.active_track].clone();
        self.play_track_obj(picked, open_stage);
    }

    pub fn play_queue_index(&mut self, q_idx: usize, open_stage: bool) {
        if self.queue.is_empty() {
            return;
        }
        self.active_queue_idx = q_idx.min(self.queue.len() - 1);
        self.start_active_queue_track(open_stage);
    }

    pub fn seek_to(&mut self, ratio: f32) {
        let clamped = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.progress = clamped;
        self.scrubbing = false;
        self.tick_lyrics();
        // Hold UI progress briefly so stale pre-seek AudioState ticks never snap the thumb back.
        self.seek_lock_until = self.clock_secs + 0.45;
        self.send_cmd(BackendCmd::Seek(clamped));
    }

    pub fn play_search_result(&mut self, idx: usize) {
        let Some(picked) = self.search_results.get(idx).cloned() else {
            return;
        };
        if let Some(pos) = self.tracks.iter().position(|t| t.id == picked.id) {
            self.play_track(pos, true);
        } else {
            self.tracks.insert(0, picked);
            self.play_track(0, true);
        }
    }

    pub fn step_track(&mut self, delta: isize) {
        if self.queue.is_empty() {
            return;
        }
        let len = self.queue.len() as isize;
        let next = self.active_queue_idx as isize + delta;
        // If reaching the end of the queue, silently fetch more personalized wave tracks!
        if next >= len && self.cmd_tx.is_some() {
            self.start_wave(self.wave_mood);
        }
        self.active_queue_idx = next.rem_euclid(len) as usize;
        if let Some(pos) = self
            .tracks
            .iter()
            .position(|t| t.id == self.queue[self.active_queue_idx].id)
        {
            self.active_track = pos;
        }
        self.start_active_queue_track(false);
    }

    pub fn set_genre(&mut self, genre: Genre) {
        let changed = self.genre != genre;
        self.genre = genre;
        if self.cmd_tx.is_some() {
            if changed {
                self.trends_loading = true;
            }
            // Allow transient cover failures to retry when switching genres.
            for u in self.tracks.iter().filter_map(|t| t.artwork_url.as_ref()) {
                self.failed_artwork.remove(u);
            }
            self.trending_req_id = self.trending_req_id.wrapping_add(1);
            self.send_cmd(BackendCmd::LoadTrending {
                req_id: self.trending_req_id,
                genre,
            });
        }
    }

    pub fn set_theme(&mut self, theme: BuiltinTheme) {
        self.theme = theme;
        self.send_cmd(BackendCmd::SaveDark(theme.is_dark()));
    }

    pub fn set_waveform(&mut self, mode: WaveformStyle) {
        self.waveform = mode;
        self.send_cmd(BackendCmd::SaveWaveform(mode));
    }

    pub fn set_codec(&mut self, codec: StreamCodec) {
        self.codec = codec;
        self.send_cmd(BackendCmd::SaveCodec(codec));
    }

    pub fn toggle_playing(&mut self) {
        let cur_id = self.current_track().id;
        if !self.playing && self.cmd_tx.is_some() && self.audio_loaded_id != cur_id {
            self.start_active_queue_track(false);
            return;
        }
        self.playing = !self.playing;
        self.send_cmd(BackendCmd::SetPlaying(self.playing));
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        self.send_cmd(BackendCmd::SetVolume(self.volume));
    }

    pub fn set_eq_preset(&mut self, preset: EqPreset) {
        self.eq_preset = preset;
        if preset != EqPreset::Custom {
            self.eq_gains = preset.gains_db();
            self.send_cmd(BackendCmd::SetEqPreset(preset));
        } else {
            self.send_cmd(BackendCmd::SetEqGains(self.eq_gains));
        }
    }

    pub fn set_eq_band(&mut self, band: usize, gain_db: f32) {
        if let Some(slot) = self.eq_gains.get_mut(band) {
            *slot = gain_db.clamp(-12.0, 12.0);
            self.eq_preset = EqPreset::Custom;
            self.send_cmd(BackendCmd::SetEqGains(self.eq_gains));
        }
    }

    pub fn reset_eq(&mut self) {
        self.eq_preset = EqPreset::Flat;
        self.eq_gains = [0.0; 10];
        self.send_cmd(BackendCmd::SetEqPreset(EqPreset::Flat));
    }

    pub fn set_eco(&mut self, enabled: bool) {
        self.eco_background = enabled;
        if enabled {
            self.live_fft = None;
        }
        self.send_cmd(BackendCmd::SaveEco(enabled));
    }

    pub fn set_output_device(&mut self, device: Option<String>) {
        self.output_device = device.clone().filter(|s| !s.is_empty());
        self.send_cmd(BackendCmd::SetOutputDevice(self.output_device.clone()));
    }

    pub fn queue_search(&mut self) {
        let query = self.search_input.text.clone();
        self.resolve_error = None;
        if query.trim().is_empty() {
            self.pending_search = None;
            self.search_results.clear();
            self.search_artists.clear();
            self.search_playlists.clear();
            self.search_loading = false;
            self.resolved_item = None;
            self.resolve_loading = false;
            return;
        }
        if normalize_soundcloud_url(&query).is_some() {
            self.search_results.clear();
            self.search_artists.clear();
            self.search_playlists.clear();
            self.search_loading = false;
            self.resolve_loading = true;
        } else {
            self.resolved_item = None;
            self.resolve_loading = false;
            self.search_loading = true;
        }
        self.pending_search = Some((query, self.clock_secs + SEARCH_DEBOUNCE_SECS));
    }

    pub fn submit_search_now(&mut self) {
        let query = self.search_input.text.trim().to_owned();
        self.pending_search = None;
        self.resolve_error = None;
        if query.is_empty() {
            self.search_results.clear();
            self.search_artists.clear();
            self.search_playlists.clear();
            self.search_loading = false;
            self.resolved_item = None;
            self.resolve_loading = false;
            return;
        }
        if let Some(url) = normalize_soundcloud_url(&query) {
            self.search_results.clear();
            self.search_artists.clear();
            self.search_playlists.clear();
            self.search_loading = false;
            self.resolve_loading = true;
            self.resolve_req_id = self.resolve_req_id.wrapping_add(1);
            self.send_cmd(BackendCmd::ResolveUrl {
                req_id: self.resolve_req_id,
                url,
            });
            return;
        }
        if self.resolved_item.is_some() {
            self.open_resolved();
            return;
        }
        self.search_loading = true;
        self.search_req_id = self.search_req_id.wrapping_add(1);
        self.send_cmd(BackendCmd::Search {
            req_id: self.search_req_id,
            query,
        });
    }

    pub fn open_create_playlist(&mut self) {
        self.create_pl_open = true;
        self.pl_error = None;
        self.pl_title_input.text.clear();
        self.pl_desc_input.text.clear();
    }

    pub fn submit_create_playlist(&mut self) {
        let title = self.pl_title_input.text.trim().to_owned();
        let description = self.pl_desc_input.text.trim().to_owned();
        if title.is_empty() {
            self.pl_error = Some("Введите название плейлиста".to_owned());
            return;
        }
        self.pl_error = None;
        if self.cmd_tx.is_none() {
            let new_pl = UiPlaylist {
                id: None,
                title,
                track_count: 0,
                color_hex: 0xFF5500,
                artwork_url: None,
                tracks: Vec::new(),
            };
            self.playlists.insert(0, new_pl);
            self.create_pl_open = false;
            return;
        }
        self.send_cmd(BackendCmd::CreatePlaylist { title, description });
    }

    pub fn clear_selected_storage(&mut self) {
        if !self.storage_chk_covers && !self.storage_chk_offline {
            return;
        }
        self.send_cmd(BackendCmd::ClearStorage {
            covers: self.storage_chk_covers,
            offline: self.storage_chk_offline,
        });
    }

    pub fn open_add_to_playlist(&mut self, track: UiTrack) {
        self.add_pl_track = Some(track);
    }

    pub fn toggle_track_in_playlist(&mut self, playlist_id: u64) {
        let Some(track) = self.add_pl_track.clone() else {
            return;
        };
        // Apply optimistic update immediately so double-clicks can never silently undo an add.
        let mut added = true;
        if let Some(pl) = self
            .playlists
            .iter_mut()
            .find(|p| p.id == Some(playlist_id))
        {
            if let Some(pos) = pl.tracks.iter().position(|t| t.id == track.id) {
                pl.tracks.remove(pos);
                added = false;
            } else {
                pl.tracks.push(track.clone());
                added = true;
            }
            pl.track_count = pl.tracks.len() as u32;
            pl.artwork_url = pl.tracks.first().and_then(|t| t.artwork_url.clone());
        }
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::ToggleTrackInPlaylist {
                playlist_id,
                track: Box::new(track),
                add: added,
            });
        }
    }

    pub fn remove_track_from_playlist(&mut self, playlist_id: u64, track: &UiTrack) {
        if let Some(pl) = self
            .playlists
            .iter_mut()
            .find(|p| p.id == Some(playlist_id))
        {
            pl.tracks.retain(|t| t.id != track.id);
            pl.track_count = pl.tracks.len() as u32;
            pl.artwork_url = pl.tracks.first().and_then(|t| t.artwork_url.clone());
        }
        if let Some(ref mut mix) = self.active_mix
            && mix.tag == "Локальный"
        {
            mix.tracks.retain(|t| t.id != track.id);
            mix.subtitle = format!("{} треков", mix.tracks.len());
            mix.artwork_url = mix.tracks.first().and_then(|t| t.artwork_url.clone());
            mix.first_track = mix.tracks.first().cloned();
        }
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::ToggleTrackInPlaylist {
                playlist_id,
                track: Box::new(track.clone()),
                add: false,
            });
        }
    }

    pub fn set_cache_limit_gb(&mut self, gb: f32) {
        let clamped = gb.round().clamp(2.0, 8.0);
        self.storage_limit_gb = clamped;
        let max_bytes = (clamped as f64 * 1024.0 * 1024.0 * 1024.0).round() as u64;
        self.send_cmd(BackendCmd::SetCacheLimit { max_bytes });
    }

    pub fn open_playlist(&mut self, pl: &UiPlaylist) {
        let is_local = pl.id.is_some_and(|id| id >= LOCAL_PLAYLIST_ID_BASE);
        let first_track = pl.tracks.first().cloned();
        self.active_mix = Some(UiMix {
            tag: if is_local {
                "Локальный"
            } else {
                "Плейлист"
            }
            .to_owned(),
            title: pl.title.clone(),
            subtitle: format!("{} треков", pl.track_count),
            owner_id: None,
            bg_hex: 0x132422,
            accent_hex: pl.color_hex,
            artwork_url: pl.artwork_url.clone(),
            first_track,
            tracks: pl.tracks.clone(),
        });
        let tracks_copy = pl.tracks.clone();
        if let Some(ref u) = pl.artwork_url {
            self.failed_artwork.remove(u);
        }
        for u in tracks_copy.iter().filter_map(|t| t.artwork_url.as_ref()) {
            self.failed_artwork.remove(u);
        }
        self.queue_artwork_url(pl.artwork_url.as_deref());
        self.queue_artwork_for_tracks(&tracks_copy);
        if let Some(pid) = pl.id {
            if !is_local {
                self.send_cmd(BackendCmd::LoadPlaylist { playlist_id: pid });
            } else {
                let missing: Vec<u64> = pl
                    .tracks
                    .iter()
                    .filter(|t| {
                        t.artwork_url.is_none() || t.transcoding_url.is_none() || t.plays.is_empty()
                    })
                    .map(|t| t.id)
                    .take(40)
                    .collect();
                if !missing.is_empty() {
                    self.send_cmd(BackendCmd::HydrateLocalPlaylist {
                        playlist_id: pid,
                        track_ids: missing,
                    });
                }
            }
        }
        self.navigate(Route::Playlist);
    }

    pub fn submit_oauth_token(&mut self) {
        let token = self.oauth_input.expose_secret(|s| {
            let trimmed = s.trim().trim_matches('"').trim_matches('\'');
            trimmed
                .strip_prefix("oauth_token=")
                .unwrap_or(trimmed)
                .trim()
                .to_owned()
        });
        self.oauth_input.clear_and_hide();
        if token.is_empty() {
            self.auth_error = Some("Сначала вставьте oauth_token".to_owned());
            return;
        }
        self.auth_error = None;
        self.send_cmd(BackendCmd::ConnectOAuth { token });
    }

    pub fn disconnect_oauth(&mut self) {
        self.oauth_input.clear_and_hide();
        self.auth_user = None;
        self.auth_error = None;
        self.send_cmd(BackendCmd::DisconnectOAuth);
    }

    /// Applies one backend event, dropping stale async responses from superseded requests.
    pub fn apply_event(&mut self, ev: BackendEvent) {
        match ev {
            BackendEvent::PrefsLoaded {
                dark,
                waveform,
                codec,
                eco,
                eq_preset,
                eq_gains,
            } => {
                self.theme = if dark {
                    BuiltinTheme::SoundCloudDark
                } else {
                    BuiltinTheme::SoundCloudLight
                };
                self.waveform = waveform;
                self.codec = codec;
                self.eco_background = eco;
                self.eq_preset = eq_preset;
                self.eq_gains = if eq_preset == EqPreset::Custom {
                    eq_gains
                } else {
                    eq_preset.gains_db()
                };
            }
            BackendEvent::AuthStatus { username, error } => {
                let succeeded = username.is_some() && error.is_none();
                self.auth_user = username;
                self.auth_error = error;
                if succeeded {
                    self.auth_modal_open = false;
                }
            }
            BackendEvent::ProfileLoaded(profile) => {
                let av = profile.avatar_url.clone();
                let bn = profile.banner_url.clone();
                self.profile = Some(profile);
                self.queue_artwork_url(av.as_deref());
                self.queue_artwork_url(bn.as_deref());
            }
            BackendEvent::WaveLoaded { mood, tracks } => {
                self.wave_mood = mood;
                self.wave_active = true;
                let filtered: Vec<UiTrack> = tracks
                    .into_iter()
                    .filter(|t| !self.disliked_ids.contains(&t.id))
                    .collect();
                if !filtered.is_empty() {
                    self.queue = filtered.clone();
                    self.active_queue_idx = 0;
                    self.queue_artwork_for_tracks(&filtered);
                    self.start_active_queue_track(false);
                }
            }
            BackendEvent::Status(status) => {
                self.live_status = status;
            }
            BackendEvent::TrendingLoaded {
                req_id,
                genre,
                tracks,
            } => {
                if req_id < self.trending_req_id {
                    return;
                }
                self.trends_loading = false;
                if tracks.is_empty() {
                    return;
                }
                if genre == self.genre || req_id == self.trending_req_id {
                    self.tracks = tracks;
                    if self.queue.is_empty() {
                        self.queue = self.tracks.clone();
                        self.active_queue_idx = 0;
                        self.active_waveform = None;
                    }
                    let cur_id = self.current_track().id;
                    self.active_track =
                        self.tracks.iter().position(|t| t.id == cur_id).unwrap_or(0);
                    let clone = self.tracks.clone();
                    for t in &clone {
                        if let Some(ref u) = t.artwork_url {
                            self.failed_artwork.remove(u);
                        }
                    }
                    self.queue_artwork_for_tracks(&clone);
                }
            }
            BackendEvent::SearchResults {
                req_id,
                tracks,
                artists,
                playlists,
            } => {
                if req_id < self.search_req_id {
                    return;
                }
                let t_clone = tracks.clone();
                let a_urls: Vec<String> = artists
                    .iter()
                    .filter_map(|a| a.avatar_url.clone())
                    .collect();
                let p_urls: Vec<String> = playlists
                    .iter()
                    .filter_map(|p| p.artwork_url.clone())
                    .collect();
                // Retry previously failed thumbnails when fresh search results arrive.
                for t in &t_clone {
                    if let Some(ref u) = t.artwork_url {
                        self.failed_artwork.remove(u);
                    }
                }
                for u in a_urls.iter().chain(p_urls.iter()) {
                    self.failed_artwork.remove(u);
                }
                self.search_loading = false;
                self.search_results = tracks;
                self.search_artists = artists;
                self.search_playlists = playlists;
                self.queue_artwork_for_tracks(&t_clone);
                for url in a_urls.into_iter().chain(p_urls) {
                    self.queue_artwork_url(Some(&url));
                }
            }
            BackendEvent::ArtworkLoaded { url, bytes } => {
                self.in_flight_artwork.remove(&url);
                self.failed_artwork.remove(&url);
                if let Some(ref cache) = self.image_cache {
                    let img = cache.load(bytes);
                    if let Some(pal) = extract_cover_palette(&img) {
                        self.feed_card_palettes.insert(url.clone(), pal);
                    }
                    self.artwork_order.retain(|u| u != &url);
                    self.artwork_order.push_back(url.clone());
                    self.artwork_cache.insert(url, img);
                    if self.artwork_cache.len() > MAX_ARTWORK_CACHE {
                        let protected = self.collect_protected_artwork();
                        let max_scan = self.artwork_order.len();
                        let mut scanned = 0usize;
                        while self.artwork_cache.len() > MAX_ARTWORK_CACHE && scanned < max_scan {
                            scanned += 1;
                            let Some(oldest) = self.artwork_order.pop_front() else {
                                break;
                            };
                            if protected.contains(&oldest) {
                                self.artwork_order.push_back(oldest);
                                continue;
                            }
                            self.artwork_cache.remove(&oldest);
                        }
                    }
                }
            }
            BackendEvent::ArtworkFailed { url } => {
                self.in_flight_artwork.remove(&url);
                self.failed_artwork.insert(url);
            }
            BackendEvent::DislikedLoaded(ids) => {
                self.disliked_ids = ids.into_iter().collect();
                self.related_tracks
                    .retain(|t| !self.disliked_ids.contains(&t.id));
            }
            BackendEvent::OutputDevicesLoaded { devices, selected } => {
                self.output_devices = devices;
                self.output_device = selected;
            }
            BackendEvent::FeedLoaded(tracks) => {
                self.feed_tracks = tracks;
                let clone = self.feed_tracks.clone();
                self.queue_artwork_for_tracks(&clone);
            }
            BackendEvent::LikesLoaded(tracks) => {
                self.liked_tracks = tracks;
                let clone = self.liked_tracks.clone();
                self.queue_artwork_for_tracks(&clone);
            }
            BackendEvent::LocalLikesLoaded(tracks) => {
                self.local_liked_tracks = tracks;
                let clone = self.local_liked_tracks.clone();
                self.queue_artwork_for_tracks(&clone);
            }
            BackendEvent::HistoryLoaded(tracks) => {
                self.history_tracks = tracks;
                let clone = self.history_tracks.clone();
                self.queue_artwork_for_tracks(&clone);
            }
            BackendEvent::OfflineListLoaded(list) => {
                self.offline_list = list;
            }
            BackendEvent::OfflineTracksLoaded(tracks) => {
                let ids: HashSet<u64> = tracks.iter().map(|t| t.id).collect();
                for t in self
                    .tracks
                    .iter_mut()
                    .chain(self.queue.iter_mut())
                    .chain(self.recent_tracks.iter_mut())
                    .chain(self.liked_tracks.iter_mut())
                    .chain(self.local_liked_tracks.iter_mut())
                    .chain(self.history_tracks.iter_mut())
                {
                    t.offline = ids.contains(&t.id);
                }
                self.offline_tracks = tracks;
                let clone = self.offline_tracks.clone();
                self.queue_artwork_for_tracks(&clone);
            }
            BackendEvent::ResumePositionsLoaded(map) => {
                self.resume_positions = map;
            }
            BackendEvent::PlaylistsLoaded(playlists) => {
                let urls: Vec<String> = playlists
                    .iter()
                    .filter_map(|p| p.artwork_url.clone())
                    .collect();
                let track_urls: Vec<String> = playlists
                    .iter()
                    .flat_map(|p| p.tracks.iter().take(4))
                    .filter_map(|t| t.artwork_url.clone())
                    .collect();
                for u in urls.iter().chain(track_urls.iter()) {
                    self.failed_artwork.remove(u);
                }
                self.playlists = playlists;
                for url in urls.into_iter().chain(track_urls) {
                    self.queue_artwork_url(Some(&url));
                }
            }
            BackendEvent::HomeShelvesLoaded {
                recent,
                mixes,
                related,
            } => {
                self.recent_tracks = recent;
                self.home_mixes = mixes;
                self.related_tracks = related
                    .into_iter()
                    .filter(|t| !self.disliked_ids.contains(&t.id))
                    .collect();
                let r_clone = self.recent_tracks.clone();
                let rel_clone = self.related_tracks.clone();
                let mix_urls: Vec<String> = self
                    .home_mixes
                    .iter()
                    .filter_map(|m| m.artwork_url.clone())
                    .collect();
                self.queue_artwork_for_tracks(&r_clone);
                self.queue_artwork_for_tracks(&rel_clone);
                for url in mix_urls {
                    self.queue_artwork_url(Some(&url));
                }
                // Keep initial queue seeded from user's personalized history / mixes, never empty.
                if self.queue.is_empty() || self.queue.first().is_some_and(|t| t.id < 1000) {
                    if !self.related_tracks.is_empty() {
                        self.queue = self.related_tracks.clone();
                        self.active_queue_idx = 0;
                    } else if !self.recent_tracks.is_empty() {
                        self.queue = self.recent_tracks.clone();
                        self.active_queue_idx = 0;
                    }
                }
            }
            BackendEvent::TrackDetailsLoaded {
                req_id,
                track_id,
                waveform,
                comments,
            } => {
                if req_id < self.details_req_id || self.current_track().id != track_id {
                    return;
                }
                if waveform.is_some() {
                    self.active_waveform = waveform;
                }
                self.comments = comments;
                let avatars: Vec<String> = self
                    .comments
                    .iter()
                    .filter_map(|c| c.avatar_url.clone())
                    .collect();
                for url in avatars {
                    self.queue_artwork_url(Some(&url));
                }
            }
            BackendEvent::PlaylistLoaded(mix) => {
                let tracks_clone = mix.tracks.clone();
                let art = mix.artwork_url.clone();
                if let Some(ref u) = art {
                    self.failed_artwork.remove(u);
                }
                for u in tracks_clone.iter().filter_map(|t| t.artwork_url.as_ref()) {
                    self.failed_artwork.remove(u);
                }
                self.active_mix = Some(*mix);
                self.queue_artwork_for_tracks(&tracks_clone);
                self.queue_artwork_url(art.as_deref());
            }
            BackendEvent::ArtistLoaded { req_id, artist } => {
                if req_id < self.artist_req_id {
                    return;
                }
                let av = artist.avatar_url.clone();
                let bn = artist.banner_url.clone();
                let tracks_clone = artist.tracks.clone();
                let pl_urls: Vec<String> = artist
                    .playlists
                    .iter()
                    .filter_map(|p| p.artwork_url.clone())
                    .collect();
                self.active_artist = Some(*artist);
                self.queue_artwork_url(av.as_deref());
                self.queue_artwork_url(bn.as_deref());
                self.queue_artwork_for_tracks(&tracks_clone);
                for url in pl_urls {
                    self.queue_artwork_url(Some(&url));
                }
            }
            BackendEvent::UrlResolved { req_id, item, .. } => {
                if req_id < self.resolve_req_id {
                    return;
                }
                self.resolve_loading = false;
                self.resolve_error = None;
                let art_url = match &item {
                    UiResolved::Track(t) => t.artwork_url.clone(),
                    UiResolved::Artist(a) => a.avatar_url.clone(),
                    UiResolved::Playlist(m) => m.artwork_url.clone(),
                };
                self.resolved_item = Some(item);
                self.queue_artwork_url(art_url.as_deref());
            }
            BackendEvent::ResolveFailed { req_id, error, .. } => {
                if req_id < self.resolve_req_id {
                    return;
                }
                self.resolve_loading = false;
                self.resolved_item = None;
                self.resolve_error = Some(error);
            }
            BackendEvent::PlaylistCreated { playlist, error } => {
                if let Some(err) = error {
                    self.pl_error = Some(err);
                } else if let Some(pl) = playlist {
                    self.pl_error = None;
                    self.create_pl_open = false;
                    self.playlists.insert(0, pl);
                }
            }
            BackendEvent::LocalPlaylistUpdated(updated) => {
                let target_id = updated.id;
                let urls: Vec<String> = updated
                    .tracks
                    .iter()
                    .filter_map(|t| t.artwork_url.clone())
                    .collect();
                if let Some(slot) = self.playlists.iter_mut().find(|p| p.id == target_id) {
                    *slot = updated.clone();
                }
                if let Some(ref mut mix) = self.active_mix
                    && mix.title == updated.title
                    && mix.tag == "Локальный"
                {
                    mix.first_track = updated.tracks.first().cloned();
                    mix.tracks = updated.tracks;
                    mix.subtitle = format!("{} треков", updated.track_count);
                    mix.artwork_url = updated.artwork_url;
                }
                for url in &urls {
                    self.failed_artwork.remove(url);
                }
                for url in urls {
                    self.queue_artwork_url(Some(&url));
                }
            }
            BackendEvent::QueueSeedRefreshed {
                seed_track_id,
                tracks,
            } => {
                if self.current_track().id != seed_track_id || tracks.is_empty() {
                    return;
                }
                let head = self.current_track().clone();
                let mut next_q = Vec::with_capacity(1 + tracks.len());
                next_q.push(head);
                next_q.extend(tracks.iter().cloned());
                self.queue = next_q;
                self.active_queue_idx = 0;
                self.queue_artwork_for_tracks(&tracks);
            }
            BackendEvent::StorageStatsLoaded(stats) => {
                self.storage_stats = stats;
                if self.storage_drag_key != Some("st-limit-slider") {
                    let gb = stats.max_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                    self.storage_limit_gb = (gb as f32).round().clamp(2.0, 8.0);
                }
            }
            BackendEvent::OfflineChanged { track_id, offline } => {
                for t in self
                    .tracks
                    .iter_mut()
                    .chain(self.queue.iter_mut())
                    .chain(self.recent_tracks.iter_mut())
                    .chain(self.liked_tracks.iter_mut())
                    .chain(self.local_liked_tracks.iter_mut())
                    .chain(self.history_tracks.iter_mut())
                    .chain(self.related_tracks.iter_mut())
                    .chain(self.feed_tracks.iter_mut())
                    .chain(self.feed_rec_tracks.iter_mut())
                    .chain(self.search_results.iter_mut())
                    .filter(|t| t.id == track_id)
                {
                    t.offline = offline;
                }
                if let Some(ref mut mix) = self.active_mix {
                    for t in mix.tracks.iter_mut().filter(|t| t.id == track_id) {
                        t.offline = offline;
                    }
                }
            }
            BackendEvent::LikeFallback { track_id, liked } => {
                // Keep each track in ONE tab only: if SoundCloud returned 403, drop it from
                // `liked_tracks` so it lives strictly under `Локальные` instead of duplicating.
                self.liked_tracks.retain(|t| t.id != track_id);
                if liked {
                    self.push_toast("Сервер отклонил лайк — сохранено локально", true);
                }
            }
            BackendEvent::AudioState {
                track_id,
                playing,
                position_secs,
                duration_secs,
                finished,
            } => {
                if self.current_track().id != track_id {
                    return;
                }
                if finished {
                    if self.repeat {
                        self.play_queue_index(self.active_queue_idx, false);
                    } else {
                        self.step_track(1);
                    }
                    return;
                }
                self.playing = playing;
                if let Some((rtid, rpos)) = self.pending_resume_seek
                    && rtid == track_id
                    && duration_secs > 1.0
                {
                    self.pending_resume_seek = None;
                    let target = (rpos * duration_secs).clamp(0.0, duration_secs - 1.0);
                    self.progress = (target / duration_secs).clamp(0.0, 1.0);
                    self.seek_lock_until = self.clock_secs + 1.0;
                    self.send_cmd(BackendCmd::Seek(target));
                }
                if duration_secs > 0.5 {
                    if !self.scrubbing && self.clock_secs >= self.seek_lock_until {
                        self.progress = (position_secs / duration_secs).clamp(0.0, 1.0);
                    }
                    let dur_u32 = duration_secs.round() as u32;
                    if let Some(qtr) = self.queue.get_mut(self.active_queue_idx)
                        && qtr.id == track_id
                    {
                        qtr.duration_sec = dur_u32;
                    }
                    if let Some(tr) = self.tracks.iter_mut().find(|t| t.id == track_id) {
                        tr.duration_sec = dur_u32;
                    }
                }
            }
            BackendEvent::AudioFft(bands) => {
                if !self.auto_eco {
                    let bass: f32 = bands[..8].iter().sum::<f32>() / 8.0;
                    self.bass_energy = self.bass_energy * 0.65 + bass * 0.35;
                    self.live_fft = Some(*bands);
                }
            }
            BackendEvent::LyricsUpdated { track_id, status } => {
                if self.current_track().id == track_id {
                    if self.lyrics_track_id != track_id {
                        self.lyrics_editing = false;
                        self.lyrics_edit_idx = None;
                    }
                    self.lyrics_track_id = track_id;
                    self.lyrics = status;
                    self.tick_lyrics();
                }
            }
            BackendEvent::WhisperStatus {
                installed,
                downloading,
                progress,
                note,
            } => {
                self.whisper_installed = installed;
                self.whisper_downloading = downloading;
                self.whisper_dl_progress = progress;
                self.whisper_status_note = note;
            }
            BackendEvent::GigaAmStatus {
                installed,
                downloading,
                progress,
                note,
            } => {
                self.gigaam_installed = installed;
                self.gigaam_downloading = downloading;
                self.gigaam_dl_progress = progress;
                self.gigaam_status_note = note;
            }
            BackendEvent::VocalSepStatus {
                installed,
                downloading,
                progress,
                note,
            } => {
                self.vocal_sep_installed = installed;
                self.vocal_sep_downloading = downloading;
                self.vocal_sep_progress = progress;
                self.vocal_sep_note = note;
            }
            BackendEvent::MediaKey(ev) => {
                use rustcloud_platform::PlatformMediaEvent;
                if self.media_keys {
                    match ev {
                        PlatformMediaEvent::PlayPause => self.toggle_playing(),
                        PlatformMediaEvent::Play if !self.playing => self.toggle_playing(),
                        PlatformMediaEvent::Pause | PlatformMediaEvent::Stop if self.playing => {
                            self.toggle_playing()
                        }
                        PlatformMediaEvent::Next => self.step_track(1),
                        PlatformMediaEvent::Previous => self.step_track(-1),
                        _ => {}
                    }
                }
            }
            BackendEvent::RolesLoaded(map) => {
                self.roles = map;
            }
            BackendEvent::UpdateAvailable(info) => {
                if let Some(upd) = info {
                    self.update_status_note = Some(format!("Доступна версия v{}", upd.version));
                    let open = !self.update_minimized;
                    self.update_info = Some(upd);
                    self.update_modal_open = open;
                } else if self.update_modal_open {
                    self.update_status_note = Some("Установлена последняя версия".to_owned());
                } else {
                    self.update_status_note = Some("Обновлений нет".to_owned());
                }
            }
            BackendEvent::UpdateProgress {
                progress,
                done_path,
                error,
            } => {
                self.update_progress = progress;
                if let Some(err) = error {
                    self.update_downloading = false;
                    self.update_status_note = Some(err);
                } else if let Some(path) = done_path {
                    self.update_downloading = false;
                    self.update_ready_path = Some(path);
                    self.update_status_note = Some("Готово к установке".to_owned());
                }
            }
            BackendEvent::LyricsCacheCleared => {
                self.lyrics = LyricsStatus::Idle;
                self.lyrics_track_id = 0;
                self.active_lyric_line = None;
                self.active_lyric_word = None;
                self.fetch_lyrics_for_current();
            }
            BackendEvent::FollowChanged { user_id, following } => {
                if following {
                    self.followed_artist_ids.insert(user_id);
                } else {
                    self.followed_artist_ids.remove(&user_id);
                }
            }
            BackendEvent::FollowingsLoaded(ids) => {
                for id in ids {
                    self.followed_artist_ids.insert(id);
                }
            }
            BackendEvent::OnboardingState(done) => {
                if !done && !self.onboarding_checked && self.cmd_tx.is_some() {
                    self.route = Route::Onboarding;
                }
                self.onboarding_checked = true;
            }
            BackendEvent::Toast { message, is_error } => {
                self.push_toast(message, is_error);
            }
            BackendEvent::FeedMoreLoaded { req_id, tracks } => {
                if req_id < self.feed_rec_req_id {
                    return;
                }
                self.feed_rec_loading = false;
                let was_empty = self.feed_rec_tracks.is_empty();
                let mut seen: HashSet<u64> = self.feed_rec_tracks.iter().map(|t| t.id).collect();
                let mut fresh: Vec<UiTrack> = tracks
                    .into_iter()
                    .filter(|t| !self.disliked_ids.contains(&t.id) && seen.insert(t.id))
                    .collect();
                // Diversity key catches both identical uploaders and reupload title prefixes (e.g. "ripsquad - ...").
                let diversity_key = |t: &UiTrack| -> String {
                    let prefix = t
                        .title
                        .split(['-', '—', '('])
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    if prefix.len() >= 4 {
                        prefix
                    } else {
                        t.artist.trim().to_ascii_lowercase()
                    }
                };
                while !fresh.is_empty() {
                    let last = self.feed_rec_tracks.last();
                    let last_artist = last.map(|t| t.artist.to_ascii_lowercase());
                    let last_key = last.map(diversity_key);
                    let idx = fresh
                        .iter()
                        .position(|t| {
                            last_artist
                                .as_deref()
                                .is_none_or(|a| !t.artist.eq_ignore_ascii_case(a))
                                && last_key.as_deref().is_none_or(|k| diversity_key(t) != k)
                        })
                        .unwrap_or(0);
                    let picked = fresh.remove(idx);
                    self.feed_rec_tracks.push(picked);
                }
                let clone = self.feed_rec_tracks.clone();
                self.queue_artwork_for_tracks(&clone);
                if was_empty
                    && self.route == Route::Feed
                    && self.feed_tab == FeedTab::Recommended
                    && let Some(first) = self.feed_rec_tracks.first().cloned()
                {
                    self.play_feed_snippet(first);
                }
            }
            BackendEvent::FeedPreviewWaveform { track_id, bars } => {
                if self.feed_preview_track_id == track_id {
                    self.feed_preview_waveform = Some(bars);
                }
            }
            BackendEvent::FeedPreviewComments { track_id, comments } => {
                if self.feed_preview_track_id == track_id {
                    self.feed_comments = comments;
                }
            }
            BackendEvent::FeedPreviewFft(bands) => {
                if self.route == Route::Feed && self.feed_preview_playing {
                    self.feed_live_fft = Some(*bands);
                }
            }
            BackendEvent::FeedPreviewState {
                track_id,
                playing,
                position_secs,
                duration_secs,
                finished,
            } => {
                if self.feed_preview_track_id != track_id {
                    return;
                }
                if finished {
                    self.feed_preview_playing = false;
                    self.feed_live_fft = None;
                    if self.route == Route::Feed {
                        self.step_feed(1);
                    }
                    return;
                }
                self.feed_preview_playing = playing;
                if duration_secs > 0.5 {
                    self.feed_preview_dur_sec = duration_secs;
                }
                if !self.scrubbing {
                    self.feed_preview_pos_sec = position_secs;
                }
            }
        }
    }

    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let ttl = if is_error { 4.6 } else { 3.2 };
        self.toasts.push(ToastItem {
            message: message.into(),
            is_error,
            created_at: self.clock_secs,
            expires_at: self.clock_secs + ttl,
        });
        if self.toasts.len() > 4 {
            let drop_n = self.toasts.len() - 4;
            self.toasts.drain(..drop_n);
        }
    }

    pub fn tick_toasts(&mut self, now_secs: f64) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| t.expires_at > now_secs);
        self.toasts.len() != before
    }

    pub fn complete_onboarding(&mut self) {
        self.onboarding_checked = true;
        self.onboarding_step = 0;
        self.send_cmd(BackendCmd::CompleteOnboarding);
        self.navigate(Route::Home);
    }

    /// Computes normalized `(start, end)` ratio for a 25-second middle-of-track Feed preview.
    pub fn feed_snippet_window(duration_sec: u32) -> (f32, f32) {
        if duration_sec < 35 {
            return (0.0, 1.0);
        }
        let dur = duration_sec as f32;
        let start = 0.45_f32;
        let end = (start + 25.0 / dur).clamp(start + 0.05, 0.98);
        (start, end)
    }

    /// Returns the clean infinite recommendation list (strictly `/related` from likes & history;
    /// falls back to cached `related_tracks` only when offline/no API handle).
    pub fn build_feed_recommendations(&self) -> Vec<UiTrack> {
        if !self.feed_rec_tracks.is_empty() || self.cmd_tx.is_some() {
            return self
                .feed_rec_tracks
                .iter()
                .filter(|t| !self.disliked_ids.contains(&t.id))
                .cloned()
                .collect();
        }
        // Offline demo fallback (no backend handle).
        self.related_tracks
            .iter()
            .chain(self.tracks.iter())
            .filter(|t| !self.disliked_ids.contains(&t.id))
            .cloned()
            .collect()
    }

    pub fn active_feed_list(&self) -> Vec<UiTrack> {
        match self.feed_tab {
            FeedTab::Recommended => self.build_feed_recommendations(),
            FeedTab::Following => self
                .feed_tracks
                .iter()
                .filter(|t| !self.disliked_ids.contains(&t.id))
                .cloned()
                .collect(),
        }
    }

    pub fn on_enter_feed(&mut self) {
        // Pause main playback cleanly without touching queue/history/player_dock.
        if self.playing {
            self.playing = false;
            if self.cmd_tx.is_some() {
                self.send_cmd(BackendCmd::SetPlaying(false));
            }
        }
        if self.feed_tab == FeedTab::Recommended && self.feed_rec_tracks.len() < 6 {
            self.request_more_feed();
        }
        let list = self.active_feed_list();
        if let Some(tr) = list
            .get(self.feed_cursor.min(list.len().saturating_sub(1)))
            .cloned()
        {
            self.play_feed_snippet(tr);
        }
    }

    pub fn request_more_feed(&mut self) {
        if self.cmd_tx.is_none() || self.feed_rec_loading {
            return;
        }
        let mut seen_seeds = HashSet::new();
        let seeds: Vec<u64> = self
            .liked_tracks
            .iter()
            .chain(self.local_liked_tracks.iter())
            .chain(self.recent_tracks.iter())
            .chain(self.history_tracks.iter())
            .map(|t| t.id)
            .filter(|id| seen_seeds.insert(*id))
            .collect();
        if seeds.is_empty() {
            return;
        }
        // Jump across seeds instead of stepping sequentially through one cluster.
        let stride = (seeds.len() / 3).max(1);
        let seed_track_id = seeds[(self.feed_seed_idx.wrapping_mul(stride)) % seeds.len()];
        self.feed_seed_idx = self.feed_seed_idx.wrapping_add(1);
        self.feed_rec_loading = true;
        self.feed_rec_req_id = self.feed_rec_req_id.wrapping_add(1);
        self.send_cmd(BackendCmd::LoadFeedMore {
            req_id: self.feed_rec_req_id,
            seed_track_id,
        });
    }

    pub fn set_feed_tab(&mut self, tab: FeedTab) {
        self.feed_tab = tab;
        self.feed_cursor = 0;
        self.stop_feed_preview();
        if tab == FeedTab::Recommended && self.feed_rec_tracks.len() < 6 {
            self.request_more_feed();
        }
        let list = self.active_feed_list();
        if let Some(tr) = list.first().cloned() {
            self.play_feed_snippet(tr);
        }
    }

    pub fn play_feed_snippet(&mut self, track: UiTrack) {
        let (start_r, end_r) = Self::feed_snippet_window(track.duration_sec);
        let dur_sec = track.duration_sec.max(1) as f32;
        self.feed_preview_active = true;
        self.feed_preview_track_id = track.id;
        self.feed_preview_playing = true;
        self.feed_preview_start_ratio = start_r;
        self.feed_preview_end_ratio = end_r;
        self.feed_preview_pos_sec = start_r * dur_sec;
        self.feed_preview_dur_sec = dur_sec;
        self.feed_preview_waveform = None;
        self.feed_comments.clear();
        self.feed_live_fft = None;
        self.queue_artwork_url(track.artwork_url.as_deref());
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::PlayFeedPreview {
                track_id: track.id,
                transcoding_url: track.transcoding_url,
                ext: track.transcoding_ext.unwrap_or_else(|| "mp4".to_owned()),
                is_hls: track.is_hls,
                duration_sec: track.duration_sec,
                start_ratio: start_r,
                waveform_url: track.waveform_url,
            });
        }
    }

    pub fn toggle_feed_preview(&mut self) {
        if self.feed_preview_track_id == 0 {
            let list = self.active_feed_list();
            if let Some(tr) = list
                .get(self.feed_cursor.min(list.len().saturating_sub(1)))
                .cloned()
            {
                self.play_feed_snippet(tr);
            }
            return;
        }
        self.feed_preview_playing = !self.feed_preview_playing;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::ToggleFeedPreview);
        }
    }

    pub fn seek_feed_preview(&mut self, ratio: f32) {
        let dur = self.feed_preview_dur_sec.max(1.0);
        let snip_start = self.feed_preview_start_ratio * dur;
        let snip_end = self.feed_preview_end_ratio * dur;
        let secs = snip_start + ratio.clamp(0.0, 0.99) * (snip_end - snip_start).max(1.0);
        self.feed_preview_pos_sec = secs;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::SeekFeedPreview(secs));
        }
    }

    pub fn stop_feed_preview(&mut self) {
        self.feed_preview_active = false;
        self.feed_preview_playing = false;
        self.feed_preview_track_id = 0;
        self.feed_preview_pos_sec = 0.0;
        self.feed_preview_waveform = None;
        self.feed_comments.clear();
        self.feed_live_fft = None;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::StopFeedPreview);
        }
    }

    pub fn play_feed_full(&mut self, track: UiTrack) {
        self.stop_feed_preview();
        self.play_track_obj(track, true);
    }

    pub fn step_feed(&mut self, delta: isize) {
        let list = self.active_feed_list();
        if list.is_empty() {
            if self.feed_tab == FeedTab::Recommended {
                self.request_more_feed();
            }
            return;
        }
        let len = list.len() as isize;
        let cur_idx = self.feed_cursor.min(list.len() - 1);
        if delta > 0
            && self.feed_preview_active
            && self.feed_preview_pos_sec
                < (self.feed_preview_end_ratio * self.feed_preview_dur_sec - 2.0)
        {
            self.feed_skipped_ids.insert(list[cur_idx].id);
        }
        let next = (cur_idx as isize + delta).rem_euclid(len) as usize;
        if next != cur_idx {
            self.feed_prev_card = Some(list[cur_idx].clone());
            self.feed_anim_dir = if delta >= 0 { 1 } else { -1 };
            self.feed_anim_started_at = self.clock_secs;
        }
        self.feed_cursor = next;
        if self.feed_tab == FeedTab::Recommended && list.len().saturating_sub(next) <= 4 {
            self.request_more_feed();
        }
        let picked = list[next].clone();
        self.play_feed_snippet(picked);
    }

    pub fn open_history(&mut self) {
        self.likes_tab = LikesTab::History;
        self.navigate(Route::Library);
    }

    pub fn delete_current_lyrics_cache(&mut self) {
        let tr = self.current_track();
        let (track_id, artist, title) = (tr.id, tr.artist.clone(), tr.title.clone());
        self.lyrics_editing = false;
        self.lyrics_edit_idx = None;
        self.lyrics_edit_snapshot = None;
        self.lyrics_undo_stack.clear();
        self.lyrics_redo_stack.clear();
        self.active_lyric_line = None;
        self.active_lyric_word = None;
        self.lyrics = LyricsStatus::NotFound;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::DeleteLyricsCache {
                track_id,
                artist,
                title,
            });
        } else {
            self.push_toast("Кэш .lrc удалён", false);
        }
    }

    pub fn start_mix_from_track(&mut self, track_id: u64) {
        let from_feed = self.route == Route::Feed;
        if from_feed {
            self.stop_feed_preview();
        }
        let found = self
            .tracks
            .iter()
            .chain(self.recent_tracks.iter())
            .chain(self.liked_tracks.iter())
            .chain(self.feed_tracks.iter())
            .chain(self.feed_rec_tracks.iter())
            .chain(self.queue.iter())
            .find(|t| t.id == track_id)
            .cloned();
        if from_feed || self.current_track().id != track_id {
            if let Some(tr) = found {
                self.play_track_obj(tr, true);
            } else if from_feed {
                self.navigate(Route::Track);
            }
        }
        self.wave_active = true;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::RefreshQueueFromSeed { track_id });
        }
        self.push_toast("Микс по треку создан", false);
    }

    pub fn connect_oauth_from_clipboard(&mut self) {
        self.auth_error = None;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::ConnectOAuthFromClipboard);
        } else {
            self.push_toast("Вставка из буфера доступна в живом приложении", false);
        }
    }

    /// Ensures online/cached lyrics are requested once for the current track.
    pub fn fetch_lyrics_for_current(&mut self) {
        let tr = self.current_track();
        let (track_id, artist, title, duration_sec) =
            (tr.id, tr.artist.clone(), tr.title.clone(), tr.duration_sec);
        if self.lyrics_track_id == track_id && !matches!(self.lyrics, LyricsStatus::Idle) {
            return;
        }
        self.lyrics_track_id = track_id;
        self.active_lyric_line = None;
        self.active_lyric_word = None;
        if self.cmd_tx.is_some() {
            self.lyrics = LyricsStatus::Loading;
            self.send_cmd(BackendCmd::FetchLyrics {
                track_id,
                artist,
                title,
                duration_sec,
                community_sync: self.community_lrc_sync,
            });
        }
    }

    pub fn start_transcribe(&mut self) {
        let tr = self.current_track();
        let (track_id, duration_sec) = (tr.id, tr.duration_sec);
        let default_m = if self.asr_engine_gigaam {
            3
        } else {
            self.whisper_model.min(2)
        };
        let eff_model = self.lyrics_run_model.unwrap_or(default_m);
        let eff_lang = self.lyrics_run_lang.unwrap_or(self.whisper_lang);
        let lang = match eff_lang {
            1 => "ru",
            2 => "en",
            _ => "auto",
        }
        .to_owned();
        let align_plain = match &self.lyrics {
            LyricsStatus::Ready(doc) if !doc.synced && !doc.lines.is_empty() => Some(doc.clone()),
            _ => None,
        };
        self.lyrics_run_menu_open = false;
        self.send_cmd(BackendCmd::StartTranscribe {
            track_id,
            duration_sec,
            lang,
            align_plain,
            use_gigaam: eff_model == 3,
            use_vocal_sep: self.use_vocal_sep,
        });
    }

    pub fn toggle_media_keys(&mut self) {
        self.media_keys = !self.media_keys;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::SetMediaKeysEnabled(self.media_keys));
        }
    }

    pub fn check_updates(&mut self) {
        self.update_status_note = Some("Проверка...".to_owned());
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::CheckUpdates);
        }
    }

    pub fn start_update_download(&mut self) {
        if let Some(info) = self.update_info.clone() {
            self.update_downloading = true;
            self.update_progress = 0.02;
            self.update_status_note = Some(format!("Загрузка v{}...", info.version));
            self.send_cmd(BackendCmd::DownloadUpdate(info));
        }
    }

    pub fn install_ready_update(&mut self) {
        if let Some(path) = self.update_ready_path.clone() {
            self.send_cmd(BackendCmd::InstallUpdate(path));
        }
    }

    pub fn export_current_lyrics(&mut self) {
        let tr = self.current_track();
        if let LyricsStatus::Ready(doc) = &self.lyrics {
            let raw_lrc = if doc.synced {
                rustcloud_core::format_lrc_lines(&doc.lines, true)
            } else {
                doc.raw_lrc.clone()
            };
            self.send_cmd(BackendCmd::ExportLyrics {
                artist: tr.artist.clone(),
                title: tr.title.clone(),
                raw_lrc,
            });
        }
    }

    pub fn import_current_lyrics(&mut self) {
        let tr = self.current_track();
        self.send_cmd(BackendCmd::ImportLyrics {
            track_id: tr.id,
            artist: tr.artist.clone(),
            title: tr.title.clone(),
            duration_sec: tr.duration_sec,
        });
    }

    pub fn cancel_transcribe(&mut self) {
        self.send_cmd(BackendCmd::CancelTranscribe);
        self.lyrics = LyricsStatus::NotFound;
    }

    pub fn toggle_karaoke(&mut self) {
        self.karaoke_open = !self.karaoke_open;
        if !self.karaoke_open {
            self.lyrics_editing = false;
            self.lyrics_edit_idx = None;
        } else {
            self.fetch_lyrics_for_current();
        }
    }

    pub fn start_manual_lrc(&mut self) {
        let tr = self.current_track();
        let (track_id, dur_ms) = (tr.id, tr.duration_sec.max(1).saturating_mul(1000));
        let now_ms = (self.progress.clamp(0.0, 1.0) * dur_ms as f32).round() as u32;
        if !matches!(self.lyrics, LyricsStatus::Ready(_)) {
            let line = rustcloud_core::LyricLine {
                start_ms: now_ms,
                end_ms: now_ms.saturating_add(3_000).min(dur_ms.max(now_ms + 500)),
                text: "Новая строка".to_owned(),
                words: rustcloud_core::interpolate_words(
                    "Новая строка",
                    now_ms,
                    now_ms.saturating_add(3_000).min(dur_ms.max(now_ms + 500)),
                ),
            };
            let doc = rustcloud_core::LyricsDoc {
                source: "user".to_owned(),
                synced: true,
                raw_lrc: rustcloud_core::format_lrc_lines(std::slice::from_ref(&line), true),
                lines: vec![line],
            };
            self.lyrics_track_id = track_id;
            self.lyrics = LyricsStatus::Ready(doc);
        }
        self.lyrics_editing = true;
        self.start_edit_lyric_line(0);
    }

    fn send_save_lyrics(&mut self, doc: rustcloud_core::LyricsDoc) {
        if self.cmd_tx.is_some() {
            let tr = self.current_track();
            let (track_id, artist, title) = (tr.id, tr.artist.clone(), tr.title.clone());
            self.send_cmd(BackendCmd::SaveLyrics {
                track_id,
                artist,
                title,
                doc,
            });
        }
    }

    fn persist_current_lyrics(&mut self) {
        let doc = if let LyricsStatus::Ready(doc) = &mut self.lyrics {
            doc.source = "user".to_owned();
            doc.raw_lrc = rustcloud_core::format_lrc_lines(&doc.lines, doc.synced);
            Some(doc.clone())
        } else {
            None
        };
        if let Some(doc) = doc {
            self.tick_lyrics();
            self.send_save_lyrics(doc);
        }
    }

    fn push_lyrics_undo(&mut self) {
        if let LyricsStatus::Ready(doc) = &self.lyrics {
            self.lyrics_undo_stack.push(doc.clone());
            if self.lyrics_undo_stack.len() > 30 {
                self.lyrics_undo_stack.remove(0);
            }
            self.lyrics_redo_stack.clear();
        }
    }

    pub fn undo_lyrics_edit(&mut self) {
        let Some(prev) = self.lyrics_undo_stack.pop() else {
            return;
        };
        if let LyricsStatus::Ready(cur) = &self.lyrics {
            self.lyrics_redo_stack.push(cur.clone());
        }
        self.lyrics = LyricsStatus::Ready(prev);
        self.lyrics_edit_idx = None;
        self.persist_current_lyrics();
    }

    pub fn redo_lyrics_edit(&mut self) {
        let Some(next) = self.lyrics_redo_stack.pop() else {
            return;
        };
        if let LyricsStatus::Ready(cur) = &self.lyrics {
            self.lyrics_undo_stack.push(cur.clone());
        }
        self.lyrics = LyricsStatus::Ready(next);
        self.lyrics_edit_idx = None;
        self.persist_current_lyrics();
    }

    pub fn cancel_lyrics_editing(&mut self) {
        if let Some(snap) = self.lyrics_edit_snapshot.take() {
            self.lyrics = LyricsStatus::Ready(snap.clone());
            self.tick_lyrics();
            self.send_save_lyrics(snap);
        }
        self.lyrics_undo_stack.clear();
        self.lyrics_redo_stack.clear();
        self.lyrics_edit_idx = None;
        self.lyrics_editing = false;
    }

    pub fn reset_lyrics_to_lrclib(&mut self) {
        let (track_id, artist, title, duration_sec) = {
            let tr = self.current_track();
            (tr.id, tr.artist.clone(), tr.title.clone(), tr.duration_sec)
        };
        self.push_lyrics_undo();
        self.lyrics_edit_idx = None;
        self.lyrics_editing = false;
        self.send_cmd(BackendCmd::ResetLyricsToLrclib {
            track_id,
            artist,
            title,
            duration_sec,
        });
    }

    /// Copies the current `.lrc` to clipboard and opens a prefilled submission issue in `rustcloud-app/lyrics`.
    pub fn role_for(&self, user_id: u64) -> Option<&str> {
        self.roles.get(&user_id).map(String::as_str)
    }

    pub fn share_current_lrc(&mut self) {
        let (track_id, artist, title) = {
            let tr = self.current_track();
            (tr.id, tr.artist.clone(), tr.title.clone())
        };
        let LyricsStatus::Ready(doc) = &self.lyrics else {
            return;
        };
        if doc.lines.is_empty() {
            return;
        }
        let raw_lrc = if doc.synced {
            rustcloud_core::format_lrc_lines(&doc.lines, true)
        } else {
            doc.raw_lrc.clone()
        };
        let mut encoded_title = String::new();
        for b in format!("LRC: {artist} - {title} ({track_id})").bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                encoded_title.push(b as char);
            } else {
                encoded_title.push_str(&format!("%{b:02X}"));
            }
        }
        let url = format!(
            "https://github.com/rustcloud-app/lyrics/issues/new?template=submit_lrc.yml&title={encoded_title}&track_id={track_id}"
        );
        self.send_cmd(BackendCmd::CopyToClipboard(raw_lrc));
        self.send_cmd(BackendCmd::OpenExternalUrl(url));
        self.push_toast("Текст .lrc скопирован — открыта форма GitHub", false);
    }

    pub fn share_track(&mut self, permalink_url: Option<String>, pos_sec: u32) {
        let Some(base) = permalink_url else {
            self.push_toast("Ссылка на трек недоступна", true);
            return;
        };
        let url = format!("{base}#t={}", rustcloud_core::format_duration(pos_sec));
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::CopyToClipboard(url));
        }
        self.push_toast("Ссылка скопирована", false);
    }

    pub fn share_current_track(&mut self) {
        let tr = self.current_track();
        let sec = (tr.duration_sec as f32 * self.progress.clamp(0.0, 1.0)).round() as u32;
        self.share_track(tr.permalink_url.clone(), sec);
    }

    pub fn add_lyric_line_now(&mut self) {
        self.push_lyrics_undo();
        let tr = self.current_track();
        let dur_ms = tr.duration_sec.max(1).saturating_mul(1000);
        let now_ms = (self.progress.clamp(0.0, 1.0) * dur_ms as f32).round() as u32;
        let end_ms = now_ms.saturating_add(3_000).min(dur_ms.max(now_ms + 500));
        let insert_idx = if let LyricsStatus::Ready(doc) = &mut self.lyrics {
            let line = rustcloud_core::LyricLine {
                start_ms: now_ms,
                end_ms,
                text: "Новая строка".to_owned(),
                words: rustcloud_core::interpolate_words("Новая строка", now_ms, end_ms),
            };
            doc.lines.push(line);
            doc.lines.sort_by_key(|l| l.start_ms);
            doc.synced = true;
            doc.lines
                .iter()
                .position(|l| l.start_ms == now_ms && l.text == "Новая строка")
                .unwrap_or(doc.lines.len().saturating_sub(1))
        } else {
            self.start_manual_lrc();
            return;
        };
        self.persist_current_lyrics();
        self.start_edit_lyric_line(insert_idx);
    }

    pub fn delete_lyric_line(&mut self, idx: usize) {
        self.push_lyrics_undo();
        if let LyricsStatus::Ready(doc) = &mut self.lyrics
            && idx < doc.lines.len()
        {
            doc.lines.remove(idx);
            if self.lyrics_edit_idx == Some(idx) {
                self.lyrics_edit_idx = None;
            }
            self.persist_current_lyrics();
        }
    }

    pub fn nudge_lyric_line(&mut self, idx: usize, delta_ms: i32) {
        self.push_lyrics_undo();
        let dur_ms = self
            .current_track()
            .duration_sec
            .max(1)
            .saturating_mul(1000);
        if let LyricsStatus::Ready(doc) = &mut self.lyrics
            && idx < doc.lines.len()
        {
            let next_start = (doc.lines[idx].start_ms as i64 + delta_ms as i64)
                .clamp(0, dur_ms.saturating_sub(200) as i64) as u32;
            let len = doc.lines[idx]
                .end_ms
                .saturating_sub(doc.lines[idx].start_ms)
                .max(600);
            let next_end = next_start
                .saturating_add(len)
                .min(dur_ms.max(next_start + 200));
            let txt = doc.lines[idx].text.clone();
            doc.lines[idx].start_ms = next_start;
            doc.lines[idx].end_ms = next_end;
            doc.lines[idx].words = rustcloud_core::interpolate_words(&txt, next_start, next_end);
            doc.lines.sort_by_key(|l| l.start_ms);
            doc.synced = true;
            self.persist_current_lyrics();
        }
    }

    pub fn split_lyric_line(&mut self, idx: usize) {
        self.push_lyrics_undo();
        if let LyricsStatus::Ready(doc) = &mut self.lyrics
            && let Some(line) = doc.lines.get(idx).cloned()
        {
            let words: Vec<&str> = line.text.split_whitespace().collect();
            if words.len() < 2 {
                return;
            }
            let mid_w = words.len() / 2;
            let left_txt = words[..mid_w].join(" ");
            let right_txt = words[mid_w..].join(" ");
            let mid_ms = line.start_ms + (line.end_ms.saturating_sub(line.start_ms)) / 2;
            let left = rustcloud_core::LyricLine {
                start_ms: line.start_ms,
                end_ms: mid_ms.max(line.start_ms + 200),
                text: left_txt.clone(),
                words: rustcloud_core::interpolate_words(
                    &left_txt,
                    line.start_ms,
                    mid_ms.max(line.start_ms + 200),
                ),
            };
            let r_end = line.end_ms.max(mid_ms + 400);
            let right = rustcloud_core::LyricLine {
                start_ms: mid_ms,
                end_ms: r_end,
                text: right_txt.clone(),
                words: rustcloud_core::interpolate_words(&right_txt, mid_ms, r_end),
            };
            doc.lines[idx] = left;
            doc.lines.insert(idx + 1, right);
            self.persist_current_lyrics();
        }
    }

    pub fn toggle_lyrics_editing(&mut self) {
        if self.lyrics_editing {
            if self.lyrics_edit_idx.is_some() {
                self.commit_edit_lyric_line();
            }
            self.lyrics_editing = false;
            self.lyrics_edit_idx = None;
            self.lyrics_edit_snapshot = None;
        } else {
            self.lyrics_editing = true;
            self.lyrics_edit_snapshot = match &self.lyrics {
                LyricsStatus::Ready(doc) => Some(doc.clone()),
                _ => None,
            };
            self.lyrics_undo_stack.clear();
            self.lyrics_redo_stack.clear();
        }
    }

    pub fn start_edit_lyric_line(&mut self, idx: usize) {
        let target_key = match &self.lyrics {
            LyricsStatus::Ready(doc) => doc
                .lines
                .get(idx)
                .map(|line| (line.start_ms, line.text.clone())),
            _ => None,
        };
        if let Some(old_idx) = self.lyrics_edit_idx
            && old_idx != idx
        {
            self.commit_edit_lyric_line();
        }
        if let LyricsStatus::Ready(doc) = &self.lyrics {
            let resolved = target_key
                .and_then(|(ms, txt)| {
                    doc.lines
                        .iter()
                        .position(|l| l.start_ms == ms && l.text == txt)
                })
                .unwrap_or(idx);
            if let Some(line) = doc.lines.get(resolved) {
                self.lyrics_edit_input.text = line.text.clone();
                self.lyrics_edit_time_input.text =
                    rustcloud_core::format_lrc_timestamp(line.start_ms);
                self.lyrics_edit_idx = Some(resolved);
            }
        }
    }

    pub fn cancel_edit_lyric_line(&mut self) {
        self.lyrics_edit_idx = None;
    }

    pub fn push_history(&mut self, tr: UiTrack) {
        self.history_tracks.retain(|t| t.id != tr.id);
        self.history_tracks.insert(0, tr);
        self.history_tracks.truncate(50);
    }

    pub fn clear_history(&mut self) {
        self.history_tracks.clear();
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::ClearHistory);
        }
    }

    pub fn auto_time_current_lyrics(&mut self) {
        let dur_ms = self
            .current_track()
            .duration_sec
            .max(1)
            .saturating_mul(1000);
        if self.whisper_installed {
            self.start_transcribe();
            return;
        }
        let updated = match &self.lyrics {
            LyricsStatus::Ready(doc) if !doc.lines.is_empty() => {
                Some(rustcloud_core::auto_time_plain_lyrics(doc, dur_ms))
            }
            _ => None,
        };
        if let Some(doc) = updated {
            self.lyrics = LyricsStatus::Ready(doc.clone());
            self.tick_lyrics();
            self.send_save_lyrics(doc);
        }
    }

    pub fn stamp_lyric_line_now(&mut self, idx: usize) {
        self.push_lyrics_undo();
        let dur_ms = self
            .current_track()
            .duration_sec
            .max(1)
            .saturating_mul(1000);
        let now_ms = (self.progress.clamp(0.0, 1.0) * dur_ms as f32).round() as u32;
        let updated = if let LyricsStatus::Ready(doc) = &mut self.lyrics
            && idx < doc.lines.len()
        {
            doc.lines[idx].start_ms = now_ms;
            if doc.lines[idx].end_ms <= now_ms {
                let fallback_end = doc
                    .lines
                    .get(idx + 1)
                    .map(|l| l.start_ms)
                    .filter(|&s| s > now_ms)
                    .unwrap_or_else(|| now_ms.saturating_add(3_000).min(dur_ms));
                doc.lines[idx].end_ms = fallback_end;
            }
            if idx > 0 && doc.lines[idx - 1].end_ms > now_ms {
                doc.lines[idx - 1].end_ms = now_ms;
                let prev_txt = doc.lines[idx - 1].text.clone();
                let (ps, pe) = (doc.lines[idx - 1].start_ms, doc.lines[idx - 1].end_ms);
                doc.lines[idx - 1].words = rustcloud_core::interpolate_words(&prev_txt, ps, pe);
            }
            let cur_txt = doc.lines[idx].text.clone();
            let (cs, ce) = (doc.lines[idx].start_ms, doc.lines[idx].end_ms);
            doc.lines[idx].words = rustcloud_core::interpolate_words(&cur_txt, cs, ce);
            doc.synced = true;
            doc.source = "user".to_owned();
            doc.raw_lrc = rustcloud_core::format_lrc_lines(&doc.lines, true);
            Some(doc.clone())
        } else {
            None
        };
        if let Some(doc) = updated {
            self.tick_lyrics();
            self.send_save_lyrics(doc);
        }
    }

    pub fn commit_edit_lyric_line(&mut self) {
        let Some(idx) = self.lyrics_edit_idx.take() else {
            return;
        };
        let new_text = self.lyrics_edit_input.text.trim().to_owned();
        if new_text.is_empty() {
            return;
        }
        self.push_lyrics_undo();
        let parsed_ts = rustcloud_core::parse_lrc_timestamp_ms(&self.lyrics_edit_time_input.text);
        let dur_ms = self
            .current_track()
            .duration_sec
            .max(1)
            .saturating_mul(1000);
        let updated = if let LyricsStatus::Ready(doc) = &mut self.lyrics
            && let Some(line) = doc.lines.get_mut(idx)
        {
            line.text = new_text.clone();
            if let Some(ms) = parsed_ts {
                let len = line.end_ms.saturating_sub(line.start_ms).max(800);
                line.start_ms = ms.min(dur_ms.saturating_sub(200));
                line.end_ms = line
                    .start_ms
                    .saturating_add(len)
                    .min(dur_ms.max(line.start_ms + 200));
                doc.synced = true;
            }
            line.words = rustcloud_core::interpolate_words(&new_text, line.start_ms, line.end_ms);
            doc.lines.sort_by_key(|l| l.start_ms);
            doc.source = "user".to_owned();
            doc.raw_lrc = rustcloud_core::format_lrc_lines(&doc.lines, doc.synced);
            Some(doc.clone())
        } else {
            None
        };
        if let Some(doc) = updated {
            self.tick_lyrics();
            self.send_save_lyrics(doc);
        }
    }

    /// Updates `(active_lyric_line, active_lyric_word)` from current playback progress.
    /// Returns `true` when either index changes so `poll()` can trigger `tx.animated()`.
    pub fn tick_lyrics(&mut self) -> bool {
        let (pos_ms, cur_id) = {
            let tr = self.current_track();
            (
                (self.progress.clamp(0.0, 1.0) * tr.duration_sec as f32 * 1000.0).round() as u32,
                tr.id,
            )
        };
        if self.lyrics_track_id != cur_id {
            return false;
        }
        let next = match &self.lyrics {
            LyricsStatus::Ready(doc) => doc.active_at(pos_ms),
            LyricsStatus::Transcribing { lines, .. } if !lines.is_empty() => {
                let last = lines.len() - 1;
                let w = lines[last].words.len().saturating_sub(1);
                Some((last, w))
            }
            _ => None,
        };
        let (nl, nw) = match next {
            Some((l, w)) => (Some(l), Some(w)),
            None => (None, None),
        };
        if nl != self.active_lyric_line || nw != self.active_lyric_word {
            self.active_lyric_line = nl;
            self.active_lyric_word = nw;
            true
        } else {
            false
        }
    }

    /// True only while continuous VSync-paced polling is needed (boot reveal, marquee, live comment, or active search).
    pub fn needs_animation_tick(&self) -> bool {
        if self.auto_eco {
            return false;
        }
        !self.boot_done
            || self.current_track().title.chars().count() > MARQUEE_THRESHOLD_CHARS
            || (self.route == Route::Track
                && (self.active_comment_idx.is_some() || self.comment_lane_open))
            || ((self.route == Route::Track || self.karaoke_open)
                && self.playing
                && (matches!(self.lyrics, LyricsStatus::Ready(ref d) if d.synced)
                    || self.hero_bg_effect == HeroBgEffect::Aurora))
            || (self.palette_open && (self.search_loading || self.resolve_loading))
    }

    /// Updates the floating comment callout strictly on each comment's exact second (`B3`).
    pub fn tick_live_comment(&mut self, now_secs: f64) -> bool {
        const ENTER_SECS: f64 = 0.22;
        const CROSSFADE_OUT_SECS: f64 = 0.16;
        const IDLE_FADE_OUT_SECS: f64 = 0.28;

        let cur_id = self.current_track().id;
        let dur = self.current_track().duration_sec;
        if cur_id != self.comment_track_id {
            self.comment_track_id = cur_id;
            self.active_comment_idx = None;
            self.comment_next_idx = None;
            self.comment_exit_at = None;
            self.comment_opacity = 0.0;
            self.comment_slide_y = 0.0;
            self.comment_lane_open = false;
            self.comment_seen_ids.clear();
            self.comment_scroll_offset = 0.0;
            self.comment_last_pos_sec = None;
        }
        if self.route != Route::Track || self.auto_eco || dur == 0 || self.comments.is_empty() {
            return false;
        }
        let pos_sec = (self.progress.clamp(0.0, 1.0) * dur as f32).floor() as u32;
        // Handle scrubbing backward by clearing future seen flags so comments replay naturally.
        if let Some(prev) = self.comment_last_pos_sec
            && pos_sec + 2 < prev
        {
            self.comment_seen_ids.retain(|&i| {
                self.comments
                    .get(i)
                    .is_some_and(|c| c.timestamp_sec <= pos_sec)
            });
        }
        let prev_sec = self.comment_last_pos_sec.unwrap_or(pos_sec);
        self.comment_last_pos_sec = Some(pos_sec);
        // Trigger strictly on exact timestamp (or exact second crossed during a frame step), never early.
        let incoming = self.comments.iter().enumerate().find(|(i, c)| {
            !self.comment_seen_ids.contains(i)
                && (c.timestamp_sec == pos_sec
                    || (prev_sec < c.timestamp_sec && c.timestamp_sec <= pos_sec))
        });

        let mut dirty = false;
        if let Some((next_i, _)) = incoming {
            self.comment_seen_ids.insert(next_i);
            if self.active_comment_idx.is_none() {
                self.active_comment_idx = Some(next_i);
                self.comment_next_idx = None;
                self.comment_shown_at = now_secs;
                self.comment_exit_at = None;
                self.comment_opacity = 0.08;
                self.comment_slide_y = 4.0;
                self.comment_lane_open = true;
                self.comment_scroll_offset = 0.0;
                return true;
            }
            // Queue the incoming comment and keep container steady during crossfade.
            self.comment_next_idx = Some(next_i);
            self.comment_lane_open = true;
            if self.comment_exit_at.is_none() {
                self.comment_exit_at = Some(now_secs);
            }
            dirty = true;
        }

        let Some(idx) = self.active_comment_idx else {
            return dirty;
        };
        let Some(c) = self.comments.get(idx) else {
            self.active_comment_idx = None;
            self.comment_next_idx = None;
            self.comment_exit_at = None;
            self.comment_opacity = 0.0;
            return true;
        };

        if let Some(exit_at) = self.comment_exit_at {
            let dur_out = if self.comment_next_idx.is_some() {
                CROSSFADE_OUT_SECS
            } else {
                IDLE_FADE_OUT_SECS
            };
            let t = ((now_secs - exit_at).max(0.0) / dur_out).min(1.0) as f32;
            if t >= 1.0 {
                if let Some(next_i) = self.comment_next_idx.take() {
                    self.active_comment_idx = Some(next_i);
                    self.comment_shown_at = now_secs;
                    self.comment_exit_at = None;
                    self.comment_opacity = 0.08;
                    self.comment_slide_y = 8.0;
                    self.comment_lane_open = true;
                    self.comment_scroll_offset = 0.0;
                } else {
                    self.active_comment_idx = None;
                    self.comment_exit_at = None;
                    self.comment_opacity = 0.0;
                    self.comment_slide_y = 0.0;
                    self.comment_scroll_offset = 0.0;
                    // Collapse immediately whenever there is an empty gap before the next comment.
                    self.comment_lane_open = false;
                }
                return true;
            }
            let eased = t * t;
            let next_op = (1.0 - eased).clamp(0.0, 1.0);
            let next_y = if self.comment_next_idx.is_some() {
                -6.0 * eased
            } else {
                6.0 * eased
            };
            if (next_op - self.comment_opacity).abs() > 0.01
                || (next_y - self.comment_slide_y).abs() > 0.1
            {
                self.comment_opacity = next_op;
                self.comment_slide_y = next_y;
                dirty = true;
            }
            return dirty;
        }

        let elapsed = (now_secs - self.comment_shown_at).max(0.0);
        let chars = c.body.chars().count();
        let overflow = ((chars as f32 * 6.4) - 252.0).max(0.0);
        let scroll_secs = (overflow / 28.0) as f64;
        let show_total = (0.9 + scroll_secs + 1.8).clamp(3.2, 8.5);
        if elapsed >= show_total {
            self.comment_exit_at = Some(now_secs);
            return true;
        }
        let enter_t = (elapsed / ENTER_SECS).min(1.0) as f32;
        let ease = 1.0 - (1.0 - enter_t) * (1.0 - enter_t);
        if (ease - self.comment_opacity).abs() > 0.01
            || ((1.0 - ease) * 8.0 - self.comment_slide_y).abs() > 0.1
        {
            self.comment_opacity = ease;
            self.comment_slide_y = (1.0 - ease) * 8.0;
            dirty = true;
        }
        let next_off = if overflow < 4.0 || elapsed < 0.9 {
            0.0
        } else {
            ((elapsed - 0.9) as f32 * 28.0).min(overflow)
        };
        if (next_off - self.comment_scroll_offset).abs() > 0.25 {
            self.comment_scroll_offset = next_off;
            dirty = true;
        }
        dirty
    }

    fn boot_waiting_for_artwork(&self) -> bool {
        !self.in_flight_artwork.is_empty()
            || !self.deferred_events.is_empty()
            || (self.cmd_tx.is_some()
                && self.artwork_cache.is_empty()
                && self.failed_artwork.is_empty()
                && self.home_mixes.is_empty()
                && self.recent_tracks.is_empty())
    }

    /// Drains debounced search triggers and incoming backend events without blocking the UI.
    pub fn drain_poll(&mut self, now_secs: f64) -> bool {
        let prev_clock = self.clock_secs;
        let dt = if prev_clock > 0.0 && now_secs > prev_clock {
            (now_secs - prev_clock).clamp(0.0, 0.25) as f32
        } else {
            0.0
        };
        self.clock_secs = now_secs;
        let mut changed = false;

        if let Some((_, deadline)) = self.pending_search
            && now_secs >= deadline
            && let Some((query, _)) = self.pending_search.take()
        {
            if let Some(url) = normalize_soundcloud_url(&query) {
                self.resolve_loading = true;
                self.resolve_req_id = self.resolve_req_id.wrapping_add(1);
                self.send_cmd(BackendCmd::ResolveUrl {
                    req_id: self.resolve_req_id,
                    url,
                });
            } else {
                self.search_req_id = self.search_req_id.wrapping_add(1);
                self.send_cmd(BackendCmd::Search {
                    req_id: self.search_req_id,
                    query,
                });
            }
            changed = true;
        }

        // Compute dominant cover accent & real 4-color quadrant palette ONCE per active cover URL.
        let active_url = self.current_track().artwork_url.clone();
        if let Some(ref url) = active_url
            && self.dominant_accent_url.as_deref() != Some(url.as_str())
            && let Some(img) = self.artwork_cache.get(url)
            && img.size().is_some()
        {
            self.dominant_accent_url = Some(url.clone());
            if let Some(pal) = extract_cover_palette(img) {
                self.cover_palette = pal;
                changed = true;
            }
            if let Some(dom) = extract_dominant_accent(img) {
                if let Some(slot) = self.queue.get_mut(self.active_queue_idx)
                    && slot.art_hex != dom
                {
                    slot.art_hex = dom;
                    changed = true;
                }
                let cur_id = self.current_track().id;
                if let Some(slot) = self.tracks.get_mut(self.active_track)
                    && slot.id == cur_id
                    && slot.art_hex != dom
                {
                    slot.art_hex = dom;
                }
            }
        }

        let animate_ui = !self.auto_eco;
        if !self.boot_done {
            if !animate_ui {
                self.boot_done = true;
                self.boot_progress = 1.0;
            } else if now_secs > 0.0 || self.boot_progress == 0.0 {
                // Anchor after the first GPU-init poll tick so cold init never burns the intro.
                if self.boot_ticks_seen < 1 {
                    self.boot_ticks_seen += 1;
                    self.boot_start_secs = Some(now_secs);
                    self.boot_progress = 0.0;
                    self.boot_echo_secs = 0.0;
                    changed = true;
                } else {
                    let start = *self.boot_start_secs.get_or_insert(now_secs);
                    let elapsed = (now_secs - start).max(0.0);
                    self.boot_echo_secs = elapsed as f32;
                    if elapsed < BOOT_INTRO_SECS {
                        self.boot_progress = ((elapsed / BOOT_INTRO_SECS) * 0.44) as f32;
                        changed = true;
                    } else if self.boot_release_secs.is_none()
                        && self.boot_waiting_for_artwork()
                        && elapsed < BOOT_HOLD_MAX_SECS
                    {
                        // Keep gentle echo pulse running while initial thumbnails load in background.
                        self.boot_progress = 0.44;
                        changed = true;
                    } else {
                        let release = *self.boot_release_secs.get_or_insert(now_secs);
                        let glide_t = ((now_secs - release).max(0.0) / BOOT_GLIDE_SECS).min(1.0);
                        self.boot_progress = (0.44 + glide_t * 0.56) as f32;
                        changed = true;
                        if glide_t >= 1.0 {
                            self.boot_done = true;
                        }
                    }
                }
            }
        }
        let next_marquee =
            compute_marquee_offset(&self.current_track().title, now_secs, animate_ui);
        if (next_marquee - self.marquee_offset).abs() > 0.25 {
            self.marquee_offset = next_marquee;
            changed = true;
        }
        // Keep polling smoothly whenever a long title is scrolling so marquee never stalls.
        let title_long = self.current_track().title.chars().count() > MARQUEE_THRESHOLD_CHARS;
        if title_long && animate_ui {
            changed = true;
        }
        // Advance ambient background phase ONLY while playing; pausing freezes the exact frame.
        let bg_playing = ((self.route == Route::Track || self.karaoke_open) && self.playing)
            || (self.route == Route::Feed && self.feed_preview_playing);
        if bg_playing && animate_ui {
            self.hero_bg_phase_secs += dt;
            changed = true;
        }
        if animate_ui
            && ((self.route == Route::Onboarding
                && self.onboarding_step == 1
                && self.waveform == WaveformStyle::Fft)
                || (self.route == Route::Trends && self.trends_loading))
        {
            changed = true;
        }
        if self.tick_live_comment(now_secs) {
            changed = true;
        }
        if self.tick_lyrics() {
            changed = true;
        }
        if self.tick_toasts(now_secs) {
            changed = true;
        }
        if !self.toasts.is_empty() && animate_ui {
            changed = true;
        }
        if self.route == Route::Feed && self.feed_prev_card.is_some() {
            if (now_secs - self.feed_anim_started_at) >= 0.34 {
                self.feed_prev_card = None;
            }
            changed = true;
        }
        if self.cmd_tx.is_some() {
            let (id, title, artist) = {
                let cur = self.current_track();
                (cur.id, cur.title.clone(), cur.artist.clone())
            };
            let sig = (id, self.playing);
            if sig != self.last_smtc_sig {
                self.last_smtc_sig = sig;
                let playing = self.playing;
                self.send_cmd(BackendCmd::UpdateMediaMetadata {
                    title,
                    artist,
                    playing,
                });
            }
        }
        if self.palette_open && (self.search_loading || self.resolve_loading) && animate_ui {
            changed = true;
        }

        // Load thumbnails IN THE BACKGROUND while Boot Reveal plays (<=2/frame during boot, <=12/frame after)
        // so Home/Trends covers appear promptly and never stall behind `deferred_events`.
        let art_budget = if self.boot_done { 12usize } else { 2usize };
        let mut events = Vec::new();
        let mut deferred = Vec::new();
        let mut art_count = 0usize;
        if let Some(ref rx) = self.evt_rx {
            while let Ok(ev) = rx.try_recv() {
                if matches!(ev, BackendEvent::ArtworkLoaded { .. }) {
                    if art_count < art_budget {
                        art_count += 1;
                        events.push(ev);
                    } else {
                        deferred.push(ev);
                    }
                } else {
                    events.push(ev);
                }
            }
        }
        for ev in events {
            self.apply_event(ev);
            changed = true;
        }
        if !deferred.is_empty() {
            self.deferred_events.extend(deferred);
        }
        if !self.deferred_events.is_empty() {
            let drain_n = art_budget
                .saturating_sub(art_count)
                .min(self.deferred_events.len());
            if drain_n > 0 {
                let batch: Vec<_> = self.deferred_events.drain(..drain_n).collect();
                for ev in batch {
                    self.apply_event(ev);
                    changed = true;
                }
            }
        }
        if !self.deferred_events.is_empty() {
            changed = true;
        }
        changed
    }
    pub fn toggle_follow_artist(&mut self, user_id: u64) {
        if self.auth_user.is_none() {
            self.auth_modal_open = true;
            return;
        }
        if self.profile.as_ref().is_some_and(|p| p.id == user_id) {
            return;
        }
        let next = if self.followed_artist_ids.contains(&user_id) {
            self.followed_artist_ids.remove(&user_id);
            false
        } else {
            self.followed_artist_ids.insert(user_id);
            true
        };
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::SetFollowing {
                user_id,
                following: next,
            });
        }
    }

    /// Launches the standalone WebView2 login window directly (without popping `auth_modal` first).
    pub fn start_webview_signin_direct(&mut self) {
        if self.debug_simulate_no_auth_exe {
            self.auth_modal_open = true;
            self.auth_step = 1;
            self.auth_error = Some(
                "Симуляция: rustcloud-auth.exe отсутствует. Докачка из GitHub Release.".to_owned(),
            );
            self.push_toast("Окно входа не найдено (симуляция)", true);
            return;
        }
        self.auth_error = None;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::StartWebViewLogin);
        }
    }

    /// Plays/pauses the first available track right inside Onboarding Step 2 so FFT reacts to real music.
    pub fn toggle_onboarding_preview(&mut self) {
        if self.playing && self.cmd_tx.is_some() {
            self.toggle_playing();
        } else if let Some(first) = self.tracks.first().cloned() {
            self.play_track_obj(first, false);
        }
    }

    pub fn open_browser_signin(&mut self) {
        self.auth_modal_open = true;
        self.auth_step = 0;
        if self.debug_simulate_no_auth_exe {
            self.auth_error = Some(
                "Симуляция: rustcloud-auth.exe отсутствует. Докачка из GitHub Release.".to_owned(),
            );
            self.push_toast("Окно входа не найдено (симуляция)", true);
            return;
        }
        self.auth_error = None;
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::StartWebViewLogin);
        }
    }

    pub fn open_system_browser_signin(&mut self) {
        self.auth_modal_open = true;
        self.auth_error = Some(
            "Войдите в браузере → F12 → Application → Cookies → soundcloud.com → скопируйте oauth_token.".to_owned(),
        );
        if self.cmd_tx.is_some() {
            self.send_cmd(BackendCmd::OpenSystemBrowserSignin);
        }
    }
}

pub fn handle_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let was_palette = s.palette_open;
    let handled = apply_key(s, ev);
    if !was_palette && s.palette_open {
        tx.focus_when_shown("palette-search", false);
    }
    handled
}

pub fn apply_key(s: &mut State, ev: &KeyEvent) -> bool {
    match ev.key {
        Key::Escape => {
            if s.add_pl_track.is_some() {
                s.add_pl_track = None;
                return true;
            }
            if s.create_pl_open {
                s.create_pl_open = false;
                return true;
            }
            if s.audio_dropdown_open {
                s.audio_dropdown_open = false;
                return true;
            }
            if s.auth_modal_open {
                s.auth_modal_open = false;
                return true;
            }
            if s.palette_open {
                s.palette_open = false;
                return true;
            }
            if s.queue_open {
                s.queue_open = false;
                return true;
            }
            if s.karaoke_open {
                if s.lyrics_edit_idx.is_some() {
                    s.cancel_edit_lyric_line();
                } else if s.lyrics_editing {
                    s.lyrics_editing = false;
                } else {
                    s.karaoke_open = false;
                }
                return true;
            }
            false
        }
        Key::BrowserBack => s.go_back(),
        Key::BrowserForward => s.go_forward(),
        Key::Media(MediaKey::PlayPause) if s.media_keys => {
            s.toggle_playing();
            true
        }
        Key::Media(MediaKey::Play) if s.media_keys => {
            if !s.playing {
                s.toggle_playing();
            }
            true
        }
        Key::Media(MediaKey::Pause | MediaKey::Stop) if s.media_keys => {
            if s.playing {
                s.toggle_playing();
            }
            true
        }
        Key::Media(MediaKey::Next) if s.media_keys => {
            s.step_track(1);
            true
        }
        Key::Media(MediaKey::Previous) if s.media_keys => {
            s.step_track(-1);
            true
        }
        Key::Command(ch)
            if matches!(ch, 'z' | 'Z' | 'я' | 'Я')
                && (ev.mods.ctrl || ev.mods.cmd)
                && s.karaoke_open
                && s.lyrics_editing =>
        {
            if ev.mods.shift {
                s.redo_lyrics_edit();
            } else {
                s.undo_lyrics_edit();
            }
            true
        }
        Key::Command(ch)
            if matches!(ch, 'y' | 'Y' | 'н' | 'Н')
                && (ev.mods.ctrl || ev.mods.cmd)
                && s.karaoke_open
                && s.lyrics_editing =>
        {
            s.redo_lyrics_edit();
            true
        }
        Key::Command(ch)
            if matches!(ch, 'k' | 'K' | 'л' | 'Л') && (ev.mods.ctrl || ev.mods.cmd) =>
        {
            s.palette_open = !s.palette_open;
            true
        }
        Key::Text(ref t)
            if (t.eq_ignore_ascii_case("k") || t == "л" || t == "Л")
                && (ev.mods.ctrl || ev.mods.cmd) =>
        {
            s.palette_open = !s.palette_open;
            true
        }
        Key::Up
            if s.route == Route::Feed
                && !s.palette_open
                && !s.auth_modal_open
                && !s.karaoke_open =>
        {
            s.step_feed(-1);
            true
        }
        Key::Down
            if s.route == Route::Feed
                && !s.palette_open
                && !s.auth_modal_open
                && !s.karaoke_open =>
        {
            s.step_feed(1);
            true
        }
        Key::Left if !s.palette_open && !s.auth_modal_open && s.route != Route::Onboarding => {
            if ev.mods.ctrl || ev.mods.cmd {
                if s.route == Route::Feed && !s.karaoke_open {
                    s.step_feed(-1);
                } else {
                    s.step_track(-1);
                }
            } else if s.route == Route::Feed && !s.karaoke_open {
                let dur = s.feed_preview_dur_sec.max(1.0);
                let lo = s.feed_preview_start_ratio * dur;
                let len = ((s.feed_preview_end_ratio - s.feed_preview_start_ratio) * dur).max(1.0);
                s.seek_feed_preview(((s.feed_preview_pos_sec - 3.0 - lo) / len).clamp(0.0, 0.99));
            } else {
                let dur = s.current_track().duration_sec.max(1) as f32;
                s.seek_to((s.progress - 5.0 / dur).clamp(0.0, 1.0));
            }
            true
        }
        Key::Right if !s.palette_open && !s.auth_modal_open && s.route != Route::Onboarding => {
            if ev.mods.ctrl || ev.mods.cmd {
                if s.route == Route::Feed && !s.karaoke_open {
                    s.step_feed(1);
                } else {
                    s.step_track(1);
                }
            } else if s.route == Route::Feed && !s.karaoke_open {
                let dur = s.feed_preview_dur_sec.max(1.0);
                let lo = s.feed_preview_start_ratio * dur;
                let len = ((s.feed_preview_end_ratio - s.feed_preview_start_ratio) * dur).max(1.0);
                s.seek_feed_preview(((s.feed_preview_pos_sec + 3.0 - lo) / len).clamp(0.0, 0.99));
            } else {
                let dur = s.current_track().duration_sec.max(1) as f32;
                s.seek_to((s.progress + 5.0 / dur).clamp(0.0, 1.0));
            }
            true
        }
        Key::Text(ref t)
            if !s.palette_open
                && !s.auth_modal_open
                && ev.mods == Mods::default()
                && s.route != Route::Onboarding
                && (t.eq_ignore_ascii_case("m") || t == "ь" || t == "Ь") =>
        {
            if s.volume > 0.01 {
                s.set_volume(0.0);
            } else {
                s.set_volume(0.78);
            }
            true
        }
        Key::Text(ref t)
            if !s.palette_open
                && !s.auth_modal_open
                && ev.mods == Mods::default()
                && s.route != Route::Onboarding
                && (t.eq_ignore_ascii_case("l") || t == "д" || t == "Д") =>
        {
            let id = s.current_track().id;
            s.toggle_like_id(id);
            true
        }
        Key::Text(ref t)
            if t == " "
                && !s.palette_open
                && !s.auth_modal_open
                && ev.mods == Mods::default()
                && s.route != Route::Onboarding =>
        {
            if s.route == Route::Feed && !s.karaoke_open {
                s.toggle_feed_preview();
            } else {
                s.toggle_playing();
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_dislike_skips_current_filters_related_and_persists() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            ..Default::default()
        };
        let first_id = s.queue[0].id;
        let second_id = s.queue[1].id;
        s.related_tracks = vec![s.queue[0].clone(), s.queue[1].clone()];
        s.tracks[0].liked = true;
        s.queue[0].liked = true;

        s.toggle_dislike(first_id);

        assert!(s.is_disliked(first_id));
        assert!(!s.tracks[0].liked);
        assert_eq!(s.current_track().id, second_id);
        assert!(s.related_tracks.iter().all(|t| t.id != first_id));
        let mut saw_save = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BackendCmd::SaveDisliked(ids) = cmd
                && ids == vec![first_id]
            {
                saw_save = true;
            }
        }
        assert!(saw_save, "expected SaveDisliked command");
    }

    #[test]
    fn audio_state_updates_duration_only_for_matching_track_id() {
        let mut s = State::default();
        let orig_trend0_dur = s.tracks[0].duration_sec;
        let mut other = s.tracks[0].clone();
        other.id = 999_999;
        other.duration_sec = 0;
        s.queue = vec![other];
        s.active_queue_idx = 0;
        s.active_track = 0;

        s.apply_event(BackendEvent::AudioState {
            track_id: 999_999,
            playing: true,
            position_secs: 12.0,
            duration_secs: 107.0,
            finished: false,
        });

        assert_eq!(s.queue[0].duration_sec, 107);
        assert_eq!(
            s.tracks[0].duration_sec, orig_trend0_dur,
            "must not overwrite unrelated trend row duration"
        );
    }

    #[test]
    fn scrubbing_blocks_stale_audio_state_from_snapping_progress_back() {
        let mut s = State {
            progress: 0.72,
            scrubbing: true,
            ..Default::default()
        };
        let cur_id = s.current_track().id;
        s.apply_event(BackendEvent::AudioState {
            track_id: cur_id,
            playing: true,
            position_secs: 10.0,
            duration_secs: 200.0,
            finished: false,
        });
        assert!((s.progress - 0.72).abs() < 0.001);
    }

    #[test]
    fn play_list_keeps_step_track_inside_mix() {
        let mut s = State::default();
        let mut m1 = s.tracks[0].clone();
        let mut m2 = s.tracks[1].clone();
        m1.id = 7001;
        m2.id = 7002;
        s.play_list(vec![m1, m2], 0, false);
        assert_eq!(s.current_track().id, 7001);
        s.step_track(1);
        assert_eq!(s.current_track().id, 7002);
    }

    #[test]
    fn artwork_failed_clears_in_flight() {
        let mut s = State::default();
        let url = "https://i1.sndcdn.com/missing.jpg".to_owned();
        s.in_flight_artwork.insert(url.clone());
        s.apply_event(BackendEvent::ArtworkFailed { url: url.clone() });
        assert!(!s.in_flight_artwork.contains(&url));
        assert!(s.failed_artwork.contains(&url));
    }

    #[test]
    fn drain_poll_caches_dominant_accent_url_once() {
        let mut s = State::default();
        let url = "https://i1.sndcdn.com/art.jpg".to_owned();
        s.queue[0].artwork_url = Some(url.clone());
        s.dominant_accent_url = Some(url);
        // Should not panic or re-scan when cached URL matches active track.
        let _ = s.drain_poll(1.0);
        assert_eq!(
            s.dominant_accent_url.as_deref(),
            Some("https://i1.sndcdn.com/art.jpg")
        );
    }

    #[test]
    fn boot_reveal_holds_while_artwork_loads_then_glides_smoothly() {
        let mut s = State {
            boot_done: false,
            boot_progress: 0.0,
            ..Default::default()
        };
        s.in_flight_artwork
            .insert("https://i1.sndcdn.com/c0.jpg".to_owned());
        assert!(s.needs_animation_tick());

        // First tick anchors clock after GPU init.
        s.drain_poll(1.0);
        assert!(!s.boot_done);
        assert!(s.boot_progress < 0.001);

        // Mid-intro advances smoothly.
        s.drain_poll(1.21);
        assert!(s.boot_progress > 0.15 && s.boot_progress < 0.30);

        // While artwork is still downloading, holds gently at echo phase (<= 2.60s).
        s.drain_poll(1.80);
        assert!(!s.boot_done);
        assert!((s.boot_progress - 0.44).abs() < 0.01);

        // Once artwork finishes, glides smoothly 0.44 -> 1.00 over 0.52s and stops ticking.
        s.in_flight_artwork.clear();
        s.drain_poll(1.85);
        s.drain_poll(2.11);
        assert!(s.boot_progress > 0.65 && s.boot_progress < 0.80);
        assert!(!s.boot_done);
        s.drain_poll(2.40);
        assert!(s.boot_done);
        assert!((s.boot_progress - 1.0).abs() < 0.001);
        assert!(!s.needs_animation_tick());
    }

    #[test]
    fn artwork_loaded_streams_during_boot_capped_at_2_per_frame() {
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..6u8 {
            let _ = tx.send(BackendEvent::ArtworkLoaded {
                url: format!("https://i1.sndcdn.com/c{i}.jpg"),
                bytes: vec![0xFF, 0xD8],
            });
        }
        let mut s = State {
            boot_done: false,
            boot_progress: 0.2,
            evt_rx: Some(rx),
            ..Default::default()
        };
        // During boot: drains at most 2 per frame so background covers load without jank.
        s.drain_poll(1.0);
        assert_eq!(s.deferred_events.len(), 4);
        s.drain_poll(1.02);
        assert_eq!(s.deferred_events.len(), 2);

        // Once boot finishes, drains up to 4 per frame.
        s.boot_done = true;
        s.drain_poll(1.04);
        assert_eq!(s.deferred_events.len(), 0);
    }

    #[test]
    fn open_artist_and_resolve_url_navigate_cleanly() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            palette_open: true,
            ..Default::default()
        };

        // URL detection clears search results and triggers ResolveUrl immediately on submit.
        s.search_input.text = "soundcloud.com/kaito-fm/sets/night-tapes".to_owned();
        s.submit_search_now();
        assert!(s.resolve_loading);
        assert!(matches!(rx.try_recv(), Ok(BackendCmd::ResolveUrl { .. })));

        // Resolved playlist opens Playlist route and closes Ctrl+K.
        let mut mix = UiMix {
            tag: "Плейлист".to_owned(),
            title: "Night Tapes EP".to_owned(),
            subtitle: "kaito.fm".to_owned(),
            owner_id: Some(77),
            bg_hex: 0x132422,
            accent_hex: 0x2D8A7E,
            artwork_url: None,
            first_track: None,
            tracks: Vec::new(),
        };
        mix.tracks.push(s.tracks[0].clone());
        s.apply_event(BackendEvent::UrlResolved {
            req_id: s.resolve_req_id,
            item: UiResolved::Playlist(Box::new(mix)),
        });
        assert!(!s.resolve_loading);
        s.open_resolved();
        assert!(!s.palette_open);
        assert_eq!(s.route, Route::Playlist);

        // Clicking artist navigates to Artist route and sends LoadArtist.
        s.open_artist(77, "kaito.fm");
        assert_eq!(s.route, Route::Artist);
        assert!(matches!(
            rx.try_recv(),
            Ok(BackendCmd::LoadArtist { user_id: 77, .. })
        ));
    }

    #[test]
    fn hotkeys_handle_cyrillic_arrows_mute_and_like() {
        let mut s = State {
            route: Route::Home,
            volume: 0.78,
            progress: 0.5,
            ..Default::default()
        };
        let ev = |key, ctrl| KeyEvent {
            key,
            mods: Mods {
                ctrl,
                ..Mods::default()
            },
        };
        // Ctrl+Л opens palette on Russian keyboard layout, and Ctrl+K via Key::Command works too.
        assert!(apply_key(&mut s, &ev(Key::Text("л".to_owned()), true)));
        assert!(s.palette_open);
        assert!(apply_key(&mut s, &ev(Key::Command('k'), true)));
        assert!(!s.palette_open);
        s.palette_open = true;
        // Space must NOT toggle playback while typing inside palette.
        let was_playing = s.playing;
        assert!(!apply_key(&mut s, &ev(Key::Text(" ".to_owned()), false)));
        assert_eq!(s.playing, was_playing);
        s.palette_open = false;

        // Right seeks forward +5s, M toggles mute, L toggles like.
        let before = s.progress;
        assert!(apply_key(&mut s, &ev(Key::Right, false)));
        assert!(s.progress > before);
        assert!(apply_key(&mut s, &ev(Key::Text("ь".to_owned()), false)));
        assert!(s.volume < 0.01);
        let before_like = s.current_track().liked;
        assert!(apply_key(&mut s, &ev(Key::Text("д".to_owned()), false)));
        assert_ne!(s.current_track().liked, before_like);
    }

    #[test]
    fn live_comment_callout_crossfades_and_clears_after_quiet_gap() {
        let mut s = State {
            route: Route::Track,
            progress: 96.0 / 258.0,
            ..Default::default()
        };
        assert!(s.tick_live_comment(10.0));
        assert!(s.comment_lane_open);
        let first_idx = s
            .active_comment_idx
            .expect("should activate comment at 01:36");
        // Ease-in brings opacity to 1.0 shortly after appearing.
        s.tick_live_comment(10.35);
        assert!(s.comment_opacity > 0.95);
        // Approaching another comment starts a crossfade instead of skipping it!
        if let Some((second_idx, c2)) = s.comments.iter().enumerate().find(|(i, _)| *i != first_idx)
        {
            s.progress = c2.timestamp_sec as f32 / s.current_track().duration_sec as f32;
            assert!(s.tick_live_comment(10.5));
            assert_eq!(s.comment_next_idx, Some(second_idx));
            assert!(s.comment_lane_open);
            assert!(s.tick_live_comment(10.75));
            assert_eq!(s.active_comment_idx, Some(second_idx));
            assert!(s.comment_lane_open);
        }
        // After full cycle + fade-out duration with no incoming comment (even if next is 2s away),
        // callout clears and lane collapses cleanly.
        s.comments.push(crate::backend::UiComment {
            author: "Later".to_owned(),
            initial: "L".to_owned(),
            avatar_url: None,
            timestamp_sec: (s.progress * s.current_track().duration_sec as f32).floor() as u32 + 2,
            body: "2 seconds later".to_owned(),
            color_hex: 0xFF5500,
        });
        assert!(s.tick_live_comment(25.0));
        assert!(s.comment_exit_at.is_some());
        assert!(s.tick_live_comment(25.5));
        assert!(s.active_comment_idx.is_none());
        assert!(!s.comment_lane_open);
    }

    #[test]
    fn carousel_drag_coasts_with_velocity_and_detects_clicks() {
        let mut c = CarouselDrag {
            max_scroll: 1000.0,
            ..Default::default()
        };
        // Short press (< 6px) counts as a click at exact content X.
        c.on_down(120.0, 1.0);
        assert_eq!(c.on_up(122.0, 1.05, false), Some((true, 122.0)));
        // Fast left flick projects forward smoothly with inertia and clamps cleanly.
        c.on_down(400.0, 2.0);
        let pos = c.on_move(250.0, 2.05);
        assert!((pos - 150.0).abs() < 0.01);
        let Some((is_click, target)) = c.on_up(250.0, 2.06, false) else {
            panic!("expected momentum glide target");
        };
        assert!(!is_click);
        assert!(target > 150.0 && target <= 1000.0);
    }

    #[test]
    fn wave_active_turns_off_when_playing_mix_or_track() {
        let mut s = State::default();
        assert!(!s.wave_active);
        s.start_wave(WaveMood::Energy);
        assert!(s.wave_active);
        let t = s.tracks[0].clone();
        s.play_track_obj(t, false);
        assert!(!s.wave_active);
        s.start_wave(WaveMood::Chill);
        assert!(s.wave_active);
        s.play_list(s.tracks.clone(), 0, false);
        assert!(!s.wave_active);
    }

    #[test]
    fn play_track_obj_refreshes_stale_queue_entry() {
        let mut s = State::default();
        let mut stale = s.tracks[0].clone();
        stale.transcoding_url = None;
        s.queue = vec![stale];
        s.active_queue_idx = 0;

        let mut fresh = s.tracks[0].clone();
        fresh.transcoding_url = Some("https://api-v2.soundcloud.com/media/fresh".to_owned());
        fresh.is_hls = true;
        s.play_track_obj(fresh.clone(), false);
        assert_eq!(s.queue[0].transcoding_url, fresh.transcoding_url);
        assert!(s.queue[0].is_hls);
    }

    #[test]
    fn toggle_like_id_syncs_all_lists_and_liked_tracks() {
        let mut s = State {
            auth_user: Some("tester".to_owned()),
            ..State::default()
        };
        let mut t = s.tracks[0].clone();
        t.id = 777;
        t.liked = false;
        s.related_tracks = vec![t.clone()];
        s.feed_tracks = vec![t.clone()];
        s.toggle_like_id(777);
        assert!(s.related_tracks[0].liked);
        assert!(s.feed_tracks[0].liked);
        assert!(s.liked_tracks.iter().any(|x| x.id == 777 && x.liked));
        assert!(!s.local_liked_tracks.iter().any(|x| x.id == 777));
        s.toggle_like_id(777);
        assert!(!s.related_tracks[0].liked);
        assert!(!s.feed_tracks[0].liked);
        assert!(!s.liked_tracks.iter().any(|x| x.id == 777));

        // Guest likes go strictly to `local_liked_tracks`, never SoundCloud's tab.
        s.auth_user = None;
        s.toggle_like_id(777);
        assert!(s.local_liked_tracks.iter().any(|x| x.id == 777 && x.liked));
        assert!(!s.liked_tracks.iter().any(|x| x.id == 777));
    }

    #[test]
    fn toggle_track_in_local_playlist_updates_count() {
        let mut s = State::default();
        let pid = LOCAL_PLAYLIST_ID_BASE;
        s.playlists.insert(
            0,
            UiPlaylist {
                id: Some(pid),
                title: "Локальный".to_owned(),
                track_count: 0,
                color_hex: 0xFF5500,
                artwork_url: None,
                tracks: Vec::new(),
            },
        );
        s.open_add_to_playlist(s.tracks[0].clone());
        s.toggle_track_in_playlist(pid);
        assert_eq!(s.playlists[0].track_count, 1);
        s.toggle_track_in_playlist(pid);
        assert_eq!(s.playlists[0].track_count, 0);
    }

    #[test]
    fn remove_track_from_playlist_updates_playlist_and_active_mix() {
        let mut s = State::default();
        let pid = LOCAL_PLAYLIST_ID_BASE + 5;
        let t0 = s.tracks[0].clone();
        let t1 = s.tracks[1].clone();
        s.playlists.insert(
            0,
            UiPlaylist {
                id: Some(pid),
                title: "Избранный микс".to_owned(),
                track_count: 2,
                color_hex: 0xFF5500,
                artwork_url: None,
                tracks: vec![t0.clone(), t1.clone()],
            },
        );
        let pl = s.playlists[0].clone();
        s.open_playlist(&pl);
        s.remove_track_from_playlist(pid, &t0);
        assert_eq!(s.playlists[0].tracks.len(), 1);
        assert_eq!(s.playlists[0].track_count, 1);
        assert_eq!(s.active_mix.as_ref().unwrap().tracks.len(), 1);
        assert_eq!(s.active_mix.as_ref().unwrap().tracks[0].id, t1.id);
    }

    #[test]
    fn live_comment_triggers_on_exact_second_only() {
        let mut s = State {
            route: Route::Track,
            progress: 95.0 / 258.0,
            ..Default::default()
        };
        assert!(!s.tick_live_comment(10.0));
        assert!(s.active_comment_idx.is_none());
        s.progress = 96.0 / 258.0;
        assert!(s.tick_live_comment(11.0));
        assert!(s.active_comment_idx.is_some());
    }

    #[test]
    fn storage_magnetic_sliders_snap_cleanly() {
        assert_eq!(magnetic_storage_limit_gb(0.0), 2.0);
        assert_eq!(magnetic_storage_limit_gb(0.333), 4.0);
        assert_eq!(magnetic_storage_limit_gb(0.666), 6.0);
        assert_eq!(magnetic_storage_limit_gb(1.0), 8.0);
        assert_eq!(magnetic_retention_idx(0.0), 0);
        assert_eq!(magnetic_retention_idx(0.66), 2);
        assert_eq!(format_bytes_ru(186 * 1024 * 1024), "186 МБ");
        assert_eq!(format_bytes_ru(2 * 1024 * 1024 * 1024), "2.0 ГБ");
    }

    #[test]
    fn tick_lyrics_updates_line_and_word_indices() {
        let mut s = State::default();
        let tid = s.current_track().id;
        let doc = rustcloud_core::parse_lrc(
            "[00:00.00] Мы ловим пульс\n[00:04.00] На частоте\n",
            "lrclib",
            10_000,
        );
        s.lyrics_track_id = tid;
        s.lyrics = LyricsStatus::Ready(doc);
        s.tracks[s.active_track].duration_sec = 10;
        s.queue[s.active_queue_idx].duration_sec = 10;
        s.progress = 0.05;
        assert!(s.tick_lyrics());
        assert_eq!(s.active_lyric_line, Some(0));
        assert_eq!(s.active_lyric_word, Some(0));
        s.progress = 0.50;
        assert!(s.tick_lyrics());
        assert_eq!(s.active_lyric_line, Some(1));
    }

    #[test]
    fn edit_lyric_line_updates_words_and_raw_lrc() {
        let mut s = State::default();
        let tid = s.current_track().id;
        let doc = rustcloud_core::parse_lrc(
            "[00:01.00] старая строка\n[00:05.00] вторая\n",
            "whisper",
            10_000,
        );
        s.lyrics_track_id = tid;
        s.lyrics = LyricsStatus::Ready(doc);
        s.lyrics_editing = true;
        s.start_edit_lyric_line(0);
        s.lyrics_edit_input.text = "новая строка здесь".to_owned();
        s.commit_edit_lyric_line();
        let LyricsStatus::Ready(saved) = &s.lyrics else {
            panic!("expected ready lyrics");
        };
        assert_eq!(saved.source, "user");
        assert_eq!(saved.lines[0].text, "новая строка здесь");
        assert_eq!(saved.lines[0].words.len(), 3);
        assert!(saved.raw_lrc.starts_with("[00:01.00] новая строка здесь"));
        assert!(s.lyrics_edit_idx.is_none());
    }

    #[test]
    fn history_and_stamp_lyric_line_work() {
        let mut s = State::default();
        let tr = s.tracks[0].clone();
        s.push_history(tr.clone());
        s.push_history(tr.clone());
        assert_eq!(s.history_tracks.len(), 1);
        assert_eq!(s.history_tracks[0].id, tr.id);

        let tid = s.current_track().id;
        s.tracks[s.active_track].duration_sec = 40;
        s.queue[s.active_queue_idx].duration_sec = 40;
        s.lyrics_track_id = tid;
        s.lyrics = LyricsStatus::Ready(rustcloud_core::parse_lrc(
            "первая\nвторая",
            "lrclib",
            40_000,
        ));
        s.progress = 0.25;
        s.stamp_lyric_line_now(0);
        let LyricsStatus::Ready(doc) = &s.lyrics else {
            panic!("expected ready lyrics");
        };
        assert!(doc.synced);
        assert_eq!(doc.lines[0].start_ms, 10_000);
    }

    #[test]
    fn manual_lrc_add_split_nudge_delete_work() {
        let mut s = State::default();
        s.tracks[s.active_track].duration_sec = 60;
        s.queue[s.active_queue_idx].duration_sec = 60;
        s.progress = 0.25;
        s.start_manual_lrc();
        s.lyrics_edit_input.text = "первая половина вторая половина".to_owned();
        s.commit_edit_lyric_line();
        s.split_lyric_line(0);
        let LyricsStatus::Ready(doc) = &s.lyrics else {
            panic!("expected ready lyrics");
        };
        assert_eq!(doc.lines.len(), 2);
        assert_eq!(doc.lines[0].text, "первая половина");
        assert_eq!(doc.lines[1].text, "вторая половина");
        s.nudge_lyric_line(0, -500);
        let LyricsStatus::Ready(doc2) = &s.lyrics else {
            panic!("expected ready lyrics");
        };
        assert_eq!(doc2.lines[0].start_ms, 14_500);
        s.add_lyric_line_now();
        let LyricsStatus::Ready(doc3) = &s.lyrics else {
            panic!("expected ready lyrics");
        };
        assert_eq!(doc3.lines.len(), 3);
        s.delete_lyric_line(2);
        let LyricsStatus::Ready(doc4) = &s.lyrics else {
            panic!("expected ready lyrics");
        };
        assert_eq!(doc4.lines.len(), 2);
    }

    #[test]
    fn lrc_undo_redo_and_cancel_restore_snapshot() {
        let mut s = State::default();
        s.tracks[s.active_track].duration_sec = 60;
        s.queue[s.active_queue_idx].duration_sec = 60;
        s.lyrics = LyricsStatus::Ready(rustcloud_core::parse_lrc(
            "[00:05.00] оригинал",
            "lrclib",
            60_000,
        ));
        s.toggle_lyrics_editing();
        s.start_edit_lyric_line(0);
        s.lyrics_edit_input.text = "изменено".to_owned();
        s.lyrics_edit_time_input.text = "00:12.50".to_owned();
        s.commit_edit_lyric_line();
        if let LyricsStatus::Ready(doc) = &s.lyrics {
            assert_eq!(doc.lines[0].text, "изменено");
            assert_eq!(doc.lines[0].start_ms, 12_500);
        }
        s.undo_lyrics_edit();
        if let LyricsStatus::Ready(doc) = &s.lyrics {
            assert_eq!(doc.lines[0].text, "оригинал");
        }
        s.redo_lyrics_edit();
        if let LyricsStatus::Ready(doc) = &s.lyrics {
            assert_eq!(doc.lines[0].text, "изменено");
        }
        s.cancel_lyrics_editing();
        if let LyricsStatus::Ready(doc) = &s.lyrics {
            assert_eq!(doc.lines[0].text, "оригинал");
            assert_eq!(doc.lines[0].start_ms, 5_000);
        }
    }

    #[test]
    fn finishing_lrc_edit_commits_open_line_and_emits_disk_save() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            ..Default::default()
        };
        s.tracks[s.active_track].duration_sec = 60;
        s.queue[s.active_queue_idx].duration_sec = 60;
        let expected_artist = s.current_track().artist.clone();
        let expected_title = s.current_track().title.clone();
        s.lyrics = LyricsStatus::Ready(rustcloud_core::parse_lrc(
            "[00:05.00] старый текст",
            "lrclib",
            60_000,
        ));
        s.toggle_lyrics_editing();
        s.start_edit_lyric_line(0);
        s.lyrics_edit_input.text = "сохранено автоматически".to_owned();
        s.toggle_lyrics_editing();
        assert!(!s.lyrics_editing);
        assert!(s.lyrics_edit_idx.is_none());
        let mut saved = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BackendCmd::SaveLyrics {
                artist, title, doc, ..
            } = cmd
            {
                assert_eq!(artist, expected_artist);
                assert_eq!(title, expected_title);
                assert_eq!(doc.source, "user");
                assert!(doc.raw_lrc.contains("сохранено автоматически"));
                saved = true;
            }
        }
        assert!(saved);
    }

    #[test]
    fn hero_bg_phase_freezes_on_pause() {
        let mut s = State {
            route: Route::Track,
            playing: true,
            ..Default::default()
        };
        s.drain_poll(1.0);
        s.drain_poll(1.1);
        let frozen = s.hero_bg_phase_secs;
        assert!(frozen > 0.0);
        s.playing = false;
        s.drain_poll(1.2);
        s.drain_poll(2.0);
        assert_eq!(s.hero_bg_phase_secs, frozen);
    }

    #[test]
    fn lyrics_run_override_leaves_settings_default_untouched() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            whisper_model: 0,
            whisper_lang: 0,
            lyrics_run_model: Some(3),
            lyrics_run_lang: Some(1),
            lyrics_run_menu_open: true,
            ..Default::default()
        };
        s.start_transcribe();
        assert_eq!(s.whisper_model, 0);
        assert_eq!(s.whisper_lang, 0);
        assert!(!s.lyrics_run_menu_open);
        match rx.try_recv().expect("StartTranscribe sent") {
            BackendCmd::StartTranscribe {
                lang, use_gigaam, ..
            } => {
                assert_eq!(lang, "ru");
                assert!(use_gigaam);
            }
            other => panic!("unexpected cmd: {other:?}"),
        }
    }

    #[test]
    fn long_track_resume_sets_pending_seek_only_over_15_min() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            ..Default::default()
        };
        let id = s.queue[0].id;
        s.queue[0].duration_sec = 1_200;
        s.progress = 0.0;
        s.resume_positions.insert(id, 0.35);
        s.start_active_queue_track(false);
        assert_eq!(s.pending_resume_seek, Some((id, 0.35)));
        assert!((s.progress - 0.35).abs() < 0.001);

        s.queue[0].duration_sec = 200;
        s.start_active_queue_track(false);
        assert_eq!(s.pending_resume_seek, None);
    }

    #[test]
    fn onboarding_state_triggers_once_and_complete_persists() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            ..Default::default()
        };
        assert_eq!(s.route, Route::Home);
        s.apply_event(BackendEvent::OnboardingState(false));
        assert_eq!(s.route, Route::Onboarding);
        assert!(s.onboarding_checked);
        s.complete_onboarding();
        assert_eq!(s.route, Route::Home);
        assert!(matches!(rx.try_recv(), Ok(BackendCmd::CompleteOnboarding)));
        // Re-receiving stale false never kicks the user back to onboarding.
        s.apply_event(BackendEvent::OnboardingState(false));
        assert_eq!(s.route, Route::Home);
    }

    #[test]
    fn followings_merge_without_losing_local_follows() {
        let mut s = State::default();
        s.followed_artist_ids.insert(101);
        s.apply_event(BackendEvent::FollowingsLoaded(vec![202, 303]));
        assert!(s.followed_artist_ids.contains(&101));
        assert!(s.followed_artist_ids.contains(&202));
        assert!(s.followed_artist_ids.contains(&303));
    }

    #[test]
    fn toasts_cap_at_four_and_expire() {
        let mut s = State {
            clock_secs: 10.0,
            ..Default::default()
        };
        for i in 0..6 {
            s.push_toast(format!("msg-{i}"), false);
        }
        assert_eq!(s.toasts.len(), 4);
        assert_eq!(s.toasts[0].message, "msg-2");
        assert!(!s.tick_toasts(12.0));
        assert!(s.tick_toasts(14.0));
        assert!(s.toasts.is_empty());
    }

    #[test]
    fn genre_switch_sets_and_clears_trends_loading() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            ..Default::default()
        };
        s.set_genre(Genre::Electronic);
        assert!(s.trends_loading);
        s.apply_event(BackendEvent::TrendingLoaded {
            req_id: s.trending_req_id,
            genre: Genre::Electronic,
            tracks: Vec::new(),
        });
        assert!(!s.trends_loading);
    }

    #[test]
    fn feed_snippet_window_uses_middle_25s_for_long_tracks() {
        let (s0, e0) = State::feed_snippet_window(20);
        assert_eq!((s0, e0), (0.0, 1.0));
        let (s1, e1) = State::feed_snippet_window(200);
        assert!((s1 - 0.45).abs() < 0.001);
        assert!((e1 - 0.575).abs() < 0.001);
    }

    #[test]
    fn feed_more_loaded_dedupes_filters_disliked_and_diversifies() {
        let mk = |id: u64, artist: &str, artist_id: u64| UiTrack {
            id,
            title: format!("t{id}"),
            artist: artist.to_owned(),
            artist_id: Some(artist_id),
            genre: Genre::Electronic,
            ..demo_ui_tracks()[0].clone()
        };
        let mut s = State::default();
        s.disliked_ids.insert(5);
        s.apply_event(BackendEvent::FeedMoreLoaded {
            req_id: s.feed_rec_req_id,
            tracks: vec![
                mk(1, "Alpha", 10),
                mk(2, "Alpha", 10),
                mk(3, "Alpha", 10),
                mk(4, "Beta", 20),
                mk(5, "Bad", 30),
                mk(1, "Alpha", 10), // dup
            ],
        });
        assert_eq!(s.feed_rec_tracks.len(), 4);
        assert!(!s.feed_rec_tracks.iter().any(|t| t.id == 5));
        let artists: Vec<&str> = s
            .feed_rec_tracks
            .iter()
            .map(|t| t.artist.as_str())
            .collect();
        assert_ne!(artists[0..3], ["Alpha", "Alpha", "Alpha"]);
    }

    #[test]
    fn feed_preview_is_isolated_from_main_track_and_stops_on_leave() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut s = State {
            cmd_tx: Some(tx),
            ..Default::default()
        };
        let main_id = s.current_track().id;
        let mut preview = demo_ui_tracks()[0].clone();
        preview.id = 888_777;
        preview.duration_sec = 180;
        s.route = Route::Feed;
        s.play_feed_snippet(preview);
        assert!(s.feed_preview_active);
        assert_eq!(s.feed_preview_track_id, 888_777);
        assert_eq!(s.current_track().id, main_id);
        s.navigate(Route::Home);
        assert!(!s.feed_preview_active);
        assert_eq!(s.feed_preview_track_id, 0);
        assert_eq!(s.current_track().id, main_id);
    }

    #[test]
    fn toggle_like_and_mix_work_on_feed_rec_tracks() {
        let mut s = State::default();
        let tr = UiTrack {
            id: 777_666,
            title: "Feed Rec".to_owned(),
            liked: false,
            duration_sec: 200,
            ..demo_ui_tracks()[0].clone()
        };
        s.feed_rec_tracks.push(tr.clone());
        s.route = Route::Feed;
        s.play_feed_snippet(tr);
        s.toggle_like_id(777_666);
        assert!(s.feed_rec_tracks[0].liked);

        s.seek_feed_preview(0.5);
        assert!((s.feed_preview_pos_sec - (0.45 * 200.0 + 12.5)).abs() < 0.2);

        s.start_mix_from_track(777_666);
        assert_eq!(s.route, Route::Track);
        assert!(!s.feed_preview_active);
        assert_eq!(s.current_track().id, 777_666);
        assert!(s.wave_active);
    }

    #[test]
    fn unlike_local_and_offline_changed_sync_all_lists() {
        let mut s = State::default();
        let mut tr = demo_ui_tracks()[0].clone();
        tr.id = 999_111;
        tr.liked = true;
        tr.offline = false;
        s.local_liked_tracks.push(tr.clone());
        s.queue.push(tr.clone());
        s.auth_user = Some("tester".to_owned());

        s.toggle_like_id(999_111);
        assert!(s.local_liked_tracks.is_empty());

        s.apply_event(BackendEvent::OfflineChanged {
            track_id: 999_111,
            offline: true,
        });
        assert!(s.queue.iter().find(|t| t.id == 999_111).unwrap().offline);
    }
}

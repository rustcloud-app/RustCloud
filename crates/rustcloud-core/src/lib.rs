//! Shared domain models, navigation routes, settings, and Phase 1 mock catalog for RustCloud.

mod lyrics;

pub use lyrics::{
    LyricLine, LyricWord, LyricsDoc, align_plain_to_whisper, auto_time_plain_lyrics,
    clean_lyrics_query, format_lrc_lines, format_lrc_timestamp, interpolate_words, parse_lrc,
    parse_lrc_timestamp_ms, parse_netease_yrc, parse_whisper_line, strip_all_brackets,
};

/// Stable SoundCloud track identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackId(pub u64);

/// Top-level screens matching the approved Penpot artboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Onboarding,
    Home,
    Trends,
    Feed,
    Library,
    Playlist,
    Artist,
    Track,
    Settings,
}

/// Ambient background effect for Now Playing and fullscreen Karaoke (user-approved set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeroBgEffect {
    #[default]
    Aurora,
    Static,
}

impl HeroBgEffect {
    pub const ALL: [Self; 2] = [Self::Aurora, Self::Static];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Aurora => "Полотно",
            Self::Static => "Минимал",
        }
    }
}

/// Active tab inside the Artist profile screen (`A1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtistTab {
    #[default]
    Tracks,
    Popular,
    Playlists,
}

impl ArtistTab {
    pub const ALL: [Self; 3] = [Self::Tracks, Self::Popular, Self::Playlists];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tracks => "Треки",
            Self::Popular => "Популярное",
            Self::Playlists => "Плейлисты",
        }
    }
}

/// Custom personal wave moods / scenarios (Yandex Music-style «Моя волна»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaveMood {
    #[default]
    MyWave,
    Energy,
    Focus,
    Night,
    Chill,
    Workout,
    Discover,
}

impl WaveMood {
    pub const ALL: [WaveMood; 7] = [
        Self::MyWave,
        Self::Energy,
        Self::Focus,
        Self::Night,
        Self::Chill,
        Self::Workout,
        Self::Discover,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::MyWave => "Моя волна",
            Self::Energy => "Энергия",
            Self::Focus => "Фокус",
            Self::Night => "Ночь",
            Self::Chill => "Чилл",
            Self::Workout => "Тренировка",
            Self::Discover => "Открытия",
        }
    }

    pub const fn search_hint(self) -> &'static str {
        match self {
            Self::MyWave => "",
            Self::Energy => "phonk electronic house",
            Self::Focus => "ambient instrumental lo-fi",
            Self::Night => "night slowed ambient darkwave",
            Self::Chill => "chill dowtempo lo-fi dub",
            Self::Workout => "hard techno drum and bass gym",
            Self::Discover => "indie underground new",
        }
    }
}

/// Genre filter tabs for Trending now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Genre {
    #[default]
    All,
    Electronic,
    Ambient,
    Breakbeat,
    LoFi,
}

impl Genre {
    pub const ALL: [Genre; 5] = [
        Self::All,
        Self::Electronic,
        Self::Ambient,
        Self::Breakbeat,
        Self::LoFi,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Все жанры",
            Self::Electronic => "Электроника",
            Self::Ambient => "Эмбиент",
            Self::Breakbeat => "Брейкбит",
            Self::LoFi => "Lo-Fi",
        }
    }
}

/// Track list density presets matching `Design.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Density {
    Compact,
    #[default]
    Default,
    Relaxed,
}

impl Density {
    /// Track list row height in logical points.
    pub const fn row_height(self) -> f32 {
        match self {
            Self::Compact => 44.0,
            Self::Default => 50.0,
            Self::Relaxed => 58.0,
        }
    }
}

/// Timeline scrubber visualizer mode embedded in the floating Player Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaveformStyle {
    #[default]
    Pulse,
    Fft,
    Line,
}

impl WaveformStyle {
    pub const ALL: [WaveformStyle; 3] = [Self::Pulse, Self::Fft, Self::Line];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pulse => "Пульс",
            Self::Fft => "FFT",
            Self::Line => "Линия",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Pulse => Self::Fft,
            Self::Fft => Self::Line,
            Self::Line => Self::Pulse,
        }
    }
}

/// Preferred audio stream codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamCodec {
    #[default]
    Opus,
    Mp3,
}

impl StreamCodec {
    pub const ALL: [StreamCodec; 2] = [Self::Opus, Self::Mp3];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Opus => "Opus",
            Self::Mp3 => "MP3",
        }
    }
}

/// Power / animation budget mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PerformanceMode {
    #[default]
    AutoEco,
    LowSpec,
    HighFps,
}

/// Minimal track metadata for lists, dock, queue, and track stage.
#[derive(Debug, Clone, Copy)]
pub struct TrackSummary {
    pub id: TrackId,
    pub rank: &'static str,
    pub title: &'static str,
    pub artist: &'static str,
    pub genre: Genre,
    pub duration_sec: u32,
    pub plays: &'static str,
    pub likes: &'static str,
    pub art_hex: u32,
    pub liked: bool,
    pub offline: bool,
}

/// Algorithmic discovery mix card on Home / Library.
#[derive(Debug, Clone, Copy)]
pub struct MixCard {
    pub tag: &'static str,
    pub code: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub bg_hex: u32,
    pub accent_hex: u32,
    pub kind: MixKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixKind {
    OrbitWave,
    EqBars,
    StationRings,
    SignalPulse,
}

/// Timed comment pinned along the track waveform.
#[derive(Debug, Clone, Copy)]
pub struct TimedComment {
    pub timestamp_sec: u32,
    pub author: &'static str,
    pub initial: &'static str,
    pub color_hex: u32,
    pub body: &'static str,
}

/// Sidebar playlist shortcut.
#[derive(Debug, Clone, Copy)]
pub struct PlaylistSummary {
    pub name: &'static str,
    pub count: u16,
    pub color_hex: u32,
}

/// Feed item for Following Stream.
#[derive(Debug, Clone, Copy)]
pub struct FeedEntry {
    pub who: &'static str,
    pub action: &'static str,
    pub track_index: usize,
    pub comments_count: u32,
}

/// Formats seconds as `MM:SS` using zero-padded tabular digits.
pub fn format_duration(seconds: u32) -> String {
    let mins = seconds / 60;
    let secs = seconds % 60;
    format!("{mins:02}:{secs:02}")
}

/// Deterministic waveform amplitudes in `0.14..=0.96` for UI preview / missing waveforms.
pub fn sample_waveform(count: usize, seed: u32) -> Vec<f32> {
    // Reduce large SoundCloud track IDs before casting to f32 so sin/cos never lose precision.
    let s = (seed % 997) as f32 * 0.73;
    (0..count)
        .map(|i| {
            let x = i as f32 * 0.85 + s;
            let v =
                0.48 + (x * 0.27).sin() * 0.24 + (x * 0.61).cos() * 0.16 + (x * 0.11).sin() * 0.14;
            v.clamp(0.14, 0.96)
        })
        .collect()
}

pub const DEMO_TRACKS: &[TrackSummary] = &[
    TrackSummary {
        id: TrackId(101),
        rank: "01",
        title: "Midnight Signal (Edit)",
        artist: "kaito.fm",
        genre: Genre::Electronic,
        duration_sec: 258,
        plays: "142K",
        likes: "4.8K",
        art_hex: 0x9E3608,
        liked: true,
        offline: true,
    },
    TrackSummary {
        id: TrackId(102),
        rank: "02",
        title: "Concrete Rain 03",
        artist: "mono.dept",
        genre: Genre::Ambient,
        duration_sec: 224,
        plays: "51K",
        likes: "1.9K",
        art_hex: 0x3C4654,
        liked: false,
        offline: false,
    },
    TrackSummary {
        id: TrackId(103),
        rank: "03",
        title: "Amber Tape Loop",
        artist: "soren",
        genre: Genre::LoFi,
        duration_sec: 309,
        plays: "38K",
        likes: "1.2K",
        art_hex: 0x87531E,
        liked: false,
        offline: true,
    },
    TrackSummary {
        id: TrackId(104),
        rank: "04",
        title: "Subway Telemetry",
        artist: "h0rizon",
        genre: Genre::Breakbeat,
        duration_sec: 176,
        plays: "74K",
        likes: "2.4K",
        art_hex: 0x236358,
        liked: false,
        offline: false,
    },
    TrackSummary {
        id: TrackId(105),
        rank: "05",
        title: "Warm Kernel",
        artist: "dima.rs",
        genre: Genre::Electronic,
        duration_sec: 242,
        plays: "29K",
        likes: "980",
        art_hex: 0x7D3C5C,
        liked: true,
        offline: false,
    },
    TrackSummary {
        id: TrackId(106),
        rank: "06",
        title: "Northbound Dub",
        artist: "mira",
        genre: Genre::Breakbeat,
        duration_sec: 372,
        plays: "18.4K",
        likes: "912",
        art_hex: 0x3A4985,
        liked: false,
        offline: false,
    },
];

pub const DEMO_MIXES: &[MixCard] = &[
    MixCard {
        tag: "Выбор дня",
        code: "01 / МИКС",
        title: "Электронный микс 01",
        subtitle: "kaito.fm, soren, mono.dept",
        bg_hex: 0x181210,
        accent_hex: 0xFF5500,
        kind: MixKind::OrbitWave,
    },
    MixCard {
        tag: "Волна недели",
        code: "02 / 128 BPM",
        title: "Брейкбит и гэридж",
        subtitle: "h0rizon, mira, nx_01",
        bg_hex: 0x0D1719,
        accent_hex: 0x4CC9B0,
        kind: MixKind::EqBars,
    },
    MixCard {
        tag: "Станция",
        code: "03 / РАДИО",
        title: "Ночной эмбиент",
        subtitle: "tidepool, kiln, dima.rs",
        bg_hex: 0x171411,
        accent_hex: 0xE2A856,
        kind: MixKind::StationRings,
    },
    MixCard {
        tag: "Похожее",
        code: "04 / ОСНОВА",
        title: "Радио Midnight Signal",
        subtitle: "По мотивам прошлой сессии",
        bg_hex: 0x1A1110,
        accent_hex: 0xFF6C24,
        kind: MixKind::SignalPulse,
    },
];

pub const DEMO_PLAYLISTS: &[PlaylistSummary] = &[
    PlaylistSummary {
        name: "Ночной кодинг",
        count: 42,
        color_hex: 0x8A3F5B,
    },
    PlaylistSummary {
        name: "Архив брейкбита",
        count: 19,
        color_hex: 0x2B7A72,
    },
    PlaylistSummary {
        name: "Ленты и даб",
        count: 27,
        color_hex: 0x9C5E26,
    },
    PlaylistSummary {
        name: "Эмбиент-эскизы",
        count: 14,
        color_hex: 0x47568C,
    },
];

pub const DEMO_COMMENTS: &[TimedComment] = &[
    TimedComment {
        timestamp_sec: 42,
        author: "mira",
        initial: "m",
        color_hex: 0x5B6EE1,
        body: "Тот самый момент, когда открывается low-pass фильтр.",
    },
    TimedComment {
        timestamp_sec: 96,
        author: "dima.rs",
        initial: "d",
        color_hex: 0xFF5500,
        body: "Саб-бас здесь идеально ложится в грув.",
    },
    TimedComment {
        timestamp_sec: 178,
        author: "nx_01",
        initial: "n",
        color_hex: 0x2D8A7E,
        body: "Невероятная ширина сцены в открытых наушниках.",
    },
];

pub const DEMO_FEED: &[FeedEntry] = &[
    FeedEntry {
        who: "mira",
        action: "опубликовала трек · 2 ч назад",
        track_index: 5,
        comments_count: 34,
    },
    FeedEntry {
        who: "soren",
        action: "репостнул · 5 ч назад",
        track_index: 2,
        comments_count: 17,
    },
    FeedEntry {
        who: "kaito.fm",
        action: "опубликовал трек · 1 д назад",
        track_index: 0,
        comments_count: 128,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_zero_pads_minutes_and_seconds() {
        assert_eq!(format_duration(96), "01:36");
        assert_eq!(format_duration(258), "04:18");
        assert_eq!(format_duration(5), "00:05");
    }

    #[test]
    fn sample_waveform_stays_within_visual_bounds() {
        let bars = sample_waveform(64, 1);
        assert_eq!(bars.len(), 64);
        assert!(bars.iter().all(|&b| (0.14..=0.96).contains(&b)));
    }

    #[test]
    fn sample_waveform_preserves_variation_for_large_ids() {
        let bars = sample_waveform(64, 2_147_483_600);
        let min = bars.iter().copied().fold(1.0f32, f32::min);
        let max = bars.iter().copied().fold(0.0f32, f32::max);
        assert!(
            max - min > 0.35,
            "large seed collapsed waveform: min={min} max={max}"
        );
    }

    #[test]
    fn waveform_style_cycles_through_all_three_modes() {
        assert_eq!(WaveformStyle::Pulse.next(), WaveformStyle::Fft);
        assert_eq!(WaveformStyle::Fft.next(), WaveformStyle::Line);
        assert_eq!(WaveformStyle::Line.next(), WaveformStyle::Pulse);
    }
}

//! Synced lyrics domain model and parsers (standard LRC, enhanced word LRC, NetEase YRC, whisper JSON).

/// Single timed word inside a lyric line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricWord {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

/// Single timed lyric line with word-level timing (real or interpolated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
    pub words: Vec<LyricWord>,
}

/// Parsed lyrics document ready for karaoke rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsDoc {
    pub source: String,
    pub synced: bool,
    pub raw_lrc: String,
    pub lines: Vec<LyricLine>,
}

impl LyricsDoc {
    /// Returns `(line_idx, word_idx)` for `pos_ms`, where `word_idx` is the currently active word
    /// within the active line (clamped to the last word once passed).
    pub fn active_at(&self, pos_ms: u32) -> Option<(usize, usize)> {
        if self.lines.is_empty() || !self.synced {
            return None;
        }
        // Binary search for the last line with start_ms <= pos_ms.
        let line_idx = match self.lines.binary_search_by_key(&pos_ms, |l| l.start_ms) {
            Ok(i) => i,
            Err(0) => return Some((0, 0)),
            Err(i) => i - 1,
        };
        let line = &self.lines[line_idx];
        if line.words.is_empty() {
            return Some((line_idx, 0));
        }
        let word_idx = line
            .words
            .iter()
            .position(|w| pos_ms < w.end_ms)
            .unwrap_or(line.words.len() - 1);
        Some((line_idx, word_idx))
    }

    /// Formats lines back to a standard LRC string for SQLite caching.
    pub fn lines_to_lrc(lines: &[LyricLine]) -> String {
        let mut out = String::new();
        for l in lines {
            let mins = l.start_ms / 60_000;
            let secs = (l.start_ms % 60_000) / 1000;
            let cs = (l.start_ms % 1000) / 10;
            out.push_str(&format!("[{mins:02}:{secs:02}.{cs:02}] {}\n", l.text));
        }
        out
    }
}

fn is_credit_line(line: &str) -> bool {
    let trimmed = line.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return true;
    }
    const CREDIT_PREFIXES: &[&str] = &[
        "作词",
        "作曲",
        "编曲",
        "混音",
        "母带",
        "制作人",
        "录音",
        "监制",
        "出品",
        "发行",
        "词:",
        "曲:",
        "词：",
        "曲：",
        "和声",
        "吉他",
        "贝斯",
        "鼓:",
        "鼓：",
        "策划",
        "统筹",
    ];
    CREDIT_PREFIXES.iter().any(|p| trimmed.starts_with(p))
}

/// Parse standard `[mm:ss.xx]` or enhanced `<mm:ss.xx>word` LRC text.
pub fn parse_lrc(raw: &str, source: &str, track_duration_ms: u32) -> LyricsDoc {
    type ParsedLine = (u32, String, Vec<(u32, String)>);
    let mut parsed: Vec<ParsedLine> = Vec::new();
    let mut plain_lines: Vec<String> = Vec::new();

    for raw_line in raw.lines() {
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        let mut rest = line;
        let mut stamps: Vec<u32> = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close];
            if let Some(ms) = parse_mm_ss(tag) {
                stamps.push(ms);
                rest = &rest[close + 1..];
            } else {
                // Metadata tag like [ar:...], [ti:...], [offset:...]
                stamps.clear();
                rest = "";
                break;
            }
        }
        if !stamps.is_empty() {
            let (plain, timed_words) = parse_enhanced_words(rest.trim());
            let clean = plain.trim_start_matches('\u{feff}').trim().to_string();
            if clean.is_empty() || is_credit_line(&clean) {
                continue;
            }
            for ts in stamps {
                parsed.push((ts, clean.clone(), timed_words.clone()));
            }
        } else if !rest.is_empty() && !line.starts_with('[') && !is_credit_line(line) {
            plain_lines.push(line.to_string());
        }
    }

    if parsed.is_empty() {
        let lines = plain_lines
            .into_iter()
            .map(|text| LyricLine {
                start_ms: 0,
                end_ms: 0,
                words: text
                    .split_whitespace()
                    .map(|w| LyricWord {
                        start_ms: 0,
                        end_ms: 0,
                        text: w.to_string(),
                    })
                    .collect(),
                text,
            })
            .collect();
        return LyricsDoc {
            source: source.to_string(),
            synced: false,
            raw_lrc: raw.to_string(),
            lines,
        };
    }

    parsed.sort_by_key(|(ts, _, _)| *ts);
    let len = parsed.len();
    let mut lines = Vec::with_capacity(len);
    for i in 0..len {
        let (start_ms, text, timed_words) = std::mem::take(&mut parsed[i]);
        let next_start = parsed.get(i + 1).map(|(ts, _, _)| *ts);
        let fallback_end = if track_duration_ms > start_ms {
            track_duration_ms.min(start_ms.saturating_add(5_000))
        } else {
            start_ms.saturating_add(4_000)
        };
        let end_ms = next_start
            .filter(|&ns| ns > start_ms)
            .unwrap_or(fallback_end);
        let words = if !timed_words.is_empty() {
            finalize_timed_words(timed_words, end_ms)
        } else {
            interpolate_words(&text, start_ms, end_ms)
        };
        lines.push(LyricLine {
            start_ms,
            end_ms,
            text,
            words,
        });
    }

    LyricsDoc {
        source: source.to_string(),
        synced: true,
        raw_lrc: raw.to_string(),
        lines,
    }
}

/// Parses NetEase `.yrc` word-timed lyrics: `[line_start,line_dur](w_start,w_dur,0)word...`
pub fn parse_netease_yrc(raw: &str, source: &str) -> Option<LyricsDoc> {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if !line.starts_with('[') {
            continue;
        }
        let Some(close) = line.find(']') else {
            continue;
        };
        let header = &line[1..close];
        let mut hparts = header.split(',');
        let (Some(ls), Some(ld)) = (
            hparts.next().and_then(|s| s.parse::<u32>().ok()),
            hparts.next().and_then(|s| s.parse::<u32>().ok()),
        ) else {
            continue;
        };
        let mut rest = &line[close + 1..];
        let mut words = Vec::new();
        let mut full = String::new();
        while let Some(open) = rest.find('(') {
            let Some(end_p) = rest[open..].find(')').map(|k| open + k) else {
                break;
            };
            let meta = &rest[open + 1..end_p];
            let after = &rest[end_p + 1..];
            let next_open = after.find('(').unwrap_or(after.len());
            let token = &after[..next_open];
            let mut mp = meta.split(',');
            if let (Some(ws), Some(wd)) = (
                mp.next().and_then(|s| s.parse::<u32>().ok()),
                mp.next().and_then(|s| s.parse::<u32>().ok()),
            ) {
                let clean = token.trim();
                if !clean.is_empty() {
                    if !full.is_empty() {
                        full.push(' ');
                    }
                    full.push_str(clean);
                    words.push(LyricWord {
                        start_ms: ws,
                        end_ms: ws.saturating_add(wd.max(40)),
                        text: clean.to_string(),
                    });
                }
            }
            rest = &after[next_open..];
        }
        if !full.is_empty() && !is_credit_line(&full) {
            lines.push(LyricLine {
                start_ms: ls,
                end_ms: ls.saturating_add(ld.max(200)),
                text: full,
                words,
            });
        }
    }
    if lines.is_empty() {
        return None;
    }
    lines.sort_by_key(|l| l.start_ms);
    let raw_lrc = LyricsDoc::lines_to_lrc(&lines);
    Some(LyricsDoc {
        source: source.to_string(),
        synced: true,
        raw_lrc,
        lines,
    })
}

/// Parses one whisper.cpp stdout segment line like: `[00:00:01.240 --> 00:00:04.520]   Hello world`.
pub fn parse_whisper_line(line: &str) -> Option<LyricLine> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    let close = trimmed.find(']')?;
    let range = &trimmed[1..close];
    let (a, b) = range.split_once("-->")?;
    let start_ms = parse_hh_mm_ss(a.trim())?;
    let end_ms = parse_hh_mm_ss(b.trim())?.max(start_ms + 200);
    let text = trimmed[close + 1..].trim();
    if text.is_empty() || text.starts_with('[') && text.ends_with(']') {
        return None;
    }
    Some(LyricLine {
        start_ms,
        end_ms,
        words: interpolate_words(text, start_ms, end_ms),
        text: text.to_string(),
    })
}

/// Formats milliseconds as `MM:SS.cs` for LRC timestamp editing.
pub fn format_lrc_timestamp(ms: u32) -> String {
    let min = ms / 60_000;
    let sec = (ms % 60_000) / 1_000;
    let cs = (ms % 1_000) / 10;
    format!("{min:02}:{sec:02}.{cs:02}")
}

/// Parses `MM:SS`, `MM:SS.cs`, `MM:SS.mmm`, or `SS(.cs)` into milliseconds.
pub fn parse_lrc_timestamp_ms(raw: &str) -> Option<u32> {
    let s = raw.trim().trim_start_matches('[').trim_end_matches(']');
    if s.is_empty() {
        return None;
    }
    let (mins, rest) = if let Some((m, r)) = s.split_once(':') {
        (m.trim().parse::<u32>().ok()?, r.trim())
    } else {
        (0, s)
    };
    let (secs, frac_ms) = if let Some((sec_s, frac_s)) = rest.split_once('.') {
        let secs = sec_s.trim().parse::<u32>().ok()?;
        let digits = frac_s.trim();
        let ms = match digits.len() {
            0 => 0,
            1 => digits.parse::<u32>().ok()? * 100,
            2 => digits.parse::<u32>().ok()? * 10,
            _ => digits[..3].parse::<u32>().ok()?,
        };
        (secs, ms)
    } else {
        (rest.parse::<u32>().ok()?, 0)
    };
    if mins > 600 || secs >= 60 && rest.contains(':') {
        return None;
    }
    Some(
        mins.saturating_mul(60_000)
            .saturating_add(secs.saturating_mul(1_000))
            .saturating_add(frac_ms),
    )
}

/// Serializes lyric lines into standard LRC (or plain lines when unsynced).
pub fn format_lrc_lines(lines: &[LyricLine], synced: bool) -> String {
    lines
        .iter()
        .map(|l| {
            if synced {
                let min = l.start_ms / 60_000;
                let sec = (l.start_ms % 60_000) / 1_000;
                let cs = (l.start_ms % 1_000) / 10;
                format!("[{min:02}:{sec:02}.{cs:02}] {}", l.text)
            } else {
                l.text.clone()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Estimates monotonic line & word timestamps for plain unsynced lyrics weighted by line length.
pub fn auto_time_plain_lyrics(doc: &LyricsDoc, duration_ms: u32) -> LyricsDoc {
    if doc.lines.is_empty() || duration_ms == 0 {
        return doc.clone();
    }
    let intro = (duration_ms as f64 * 0.05) as u32;
    let outro = (duration_ms as f64 * 0.03) as u32;
    let span = duration_ms.saturating_sub(intro + outro).max(1_000);
    let weights: Vec<u32> = doc
        .lines
        .iter()
        .map(|l| l.text.chars().count().max(4) as u32)
        .collect();
    let total_w: u64 = weights.iter().map(|&w| u64::from(w)).sum::<u64>().max(1);
    let mut cursor = intro;
    let mut out = Vec::with_capacity(doc.lines.len());
    for (i, line) in doc.lines.iter().enumerate() {
        let dur = if i + 1 == doc.lines.len() {
            duration_ms.saturating_sub(outro).saturating_sub(cursor)
        } else {
            ((u64::from(weights[i]) * u64::from(span)) / total_w) as u32
        }
        .max(1_200);
        let end_ms = cursor.saturating_add(dur).min(duration_ms);
        out.push(LyricLine {
            start_ms: cursor,
            end_ms,
            text: line.text.clone(),
            words: interpolate_words(&line.text, cursor, end_ms),
        });
        cursor = end_ms;
    }
    let raw_lrc = format_lrc_lines(&out, true);
    LyricsDoc {
        source: "user".to_owned(),
        synced: true,
        raw_lrc,
        lines: out,
    }
}

/// Aligns known clean plain lyrics onto real Whisper speech timestamps via monotonic token
/// overlap, interpolating any unmatched gaps smoothly between anchored lines.
pub fn align_plain_to_whisper(
    plain: &LyricsDoc,
    whisper: &[LyricLine],
    duration_ms: u32,
) -> LyricsDoc {
    if plain.lines.is_empty() || whisper.is_empty() {
        return auto_time_plain_lyrics(plain, duration_ms);
    }
    let norm = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 2)
            .map(str::to_owned)
            .collect()
    };
    let n = plain.lines.len();
    let mut anchors: Vec<Option<(u32, u32)>> = vec![None; n];
    let mut w_cursor = 0usize;
    for (i, line) in plain.lines.iter().enumerate() {
        let p_toks = norm(&line.text);
        if p_toks.is_empty() {
            continue;
        }
        let mut best: Option<(usize, usize)> = None; // (w_idx, overlap)
        let search_end = (w_cursor + 6).min(whisper.len());
        for (wi, wl) in whisper.iter().enumerate().take(search_end).skip(w_cursor) {
            let w_toks = norm(&wl.text);
            let overlap = p_toks.iter().filter(|t| w_toks.contains(*t)).count();
            if overlap > 0 && best.is_none_or(|(_, bo)| overlap > bo) {
                best = Some((wi, overlap));
            }
        }
        if let Some((wi, _)) = best {
            anchors[i] = Some((whisper[wi].start_ms, whisper[wi].end_ms));
            w_cursor = wi + 1;
        }
    }
    // Interpolate missing anchor timestamps strictly monotonically between known anchors.
    let mut times: Vec<(u32, u32)> = vec![(0, 0); n];
    let mut i = 0usize;
    while i < n {
        if let Some(t) = anchors[i] {
            times[i] = t;
            i += 1;
            continue;
        }
        let start_idx = i;
        while i < n && anchors[i].is_none() {
            i += 1;
        }
        let gap_len = (i - start_idx) as u32;
        let lo = if start_idx > 0 {
            times[start_idx - 1].1
        } else {
            whisper.first().map_or(0, |w| w.start_ms)
        };
        let hi = if i < n {
            anchors[i].map_or(duration_ms, |a| a.0)
        } else {
            duration_ms.max(lo.saturating_add(gap_len * 2_000))
        };
        let step = hi.saturating_sub(lo).max(gap_len * 600) / gap_len;
        for (k, slot) in times[start_idx..i].iter_mut().enumerate() {
            let s = lo.saturating_add(step * k as u32);
            let e = s
                .saturating_add(step.max(600))
                .min(duration_ms.max(s + 600));
            *slot = (s, e);
        }
    }
    let out: Vec<LyricLine> = plain
        .lines
        .iter()
        .enumerate()
        .map(|(idx, l)| {
            let (s, e) = times[idx];
            LyricLine {
                start_ms: s,
                end_ms: e.max(s + 200),
                text: l.text.clone(),
                words: interpolate_words(&l.text, s, e.max(s + 200)),
            }
        })
        .collect();
    let raw_lrc = format_lrc_lines(&out, true);
    LyricsDoc {
        source: "aligned".to_owned(),
        synced: true,
        raw_lrc,
        lines: out,
    }
}

/// Interpolates word timings across `[start_ms, end_ms]` proportional to character length.
pub fn interpolate_words(text: &str, start_ms: u32, end_ms: u32) -> Vec<LyricWord> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let span = end_ms.saturating_sub(start_ms).max(parts.len() as u32 * 40);
    let total_weight: u32 = parts.iter().map(|w| w.chars().count().max(1) as u32).sum();
    let mut cursor = start_ms;
    let mut out = Vec::with_capacity(parts.len());
    for (i, w) in parts.iter().enumerate() {
        let weight = w.chars().count().max(1) as u32;
        let dur = if i + 1 == parts.len() {
            start_ms.saturating_add(span).saturating_sub(cursor)
        } else {
            ((span as u64 * weight as u64) / total_weight.max(1) as u64) as u32
        };
        let word_end = cursor.saturating_add(dur.max(20));
        out.push(LyricWord {
            start_ms: cursor,
            end_ms: word_end,
            text: (*w).to_string(),
        });
        cursor = word_end;
    }
    out
}

fn parse_mm_ss(tag: &str) -> Option<u32> {
    let (m_str, rest) = tag.split_once(':')?;
    let mins: u32 = m_str.trim().parse().ok()?;
    let (s_str, frac_str) = match rest.split_once('.') {
        Some((s, f)) => (s, f),
        None => (rest, "0"),
    };
    let secs: u32 = s_str.trim().parse().ok()?;
    let ms = parse_frac_ms(frac_str.trim())?;
    Some(mins * 60_000 + secs * 1_000 + ms)
}

fn parse_hh_mm_ss(s: &str) -> Option<u32> {
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec_part) = match parts.as_slice() {
        [h, m, sec] => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?, *sec),
        [m, sec] => (0, m.parse::<u32>().ok()?, *sec),
        _ => return None,
    };
    let (s_str, frac) = sec_part
        .split_once('.')
        .or_else(|| sec_part.split_once(','))
        .unwrap_or((sec_part, "0"));
    let secs = s_str.parse::<u32>().ok()?;
    let ms = parse_frac_ms(frac)?;
    Some(h * 3_600_000 + m * 60_000 + secs * 1_000 + ms)
}

fn parse_frac_ms(frac: &str) -> Option<u32> {
    let digits: String = frac.chars().take(3).collect();
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let val: u32 = digits.parse().ok()?;
    Some(match digits.len() {
        1 => val * 100,
        2 => val * 10,
        _ => val,
    })
}

fn parse_enhanced_words(input: &str) -> (String, Vec<(u32, String)>) {
    if !input.contains('<') {
        return (input.to_string(), Vec::new());
    }
    let mut rest = input;
    let mut plain = String::new();
    let mut timed = Vec::new();
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>').map(|k| open + k) else {
            break;
        };
        let tag = &rest[open + 1..close];
        let Some(ms) = parse_mm_ss(tag) else {
            rest = &rest[close + 1..];
            continue;
        };
        let after = &rest[close + 1..];
        let next_open = after.find('<').unwrap_or(after.len());
        let word = after[..next_open].trim();
        if !word.is_empty() {
            if !plain.is_empty() {
                plain.push(' ');
            }
            plain.push_str(word);
            timed.push((ms, word.to_string()));
        }
        rest = &after[next_open..];
    }
    if timed.is_empty() {
        (input.to_string(), Vec::new())
    } else {
        (plain, timed)
    }
}

fn finalize_timed_words(timed: Vec<(u32, String)>, line_end_ms: u32) -> Vec<LyricWord> {
    timed
        .iter()
        .enumerate()
        .map(|(i, (ws, word))| {
            let end_ms = timed
                .get(i + 1)
                .map(|(ns, _)| *ns)
                .filter(|&ns| ns > *ws)
                .unwrap_or(line_end_ms.max(ws.saturating_add(80)));
            LyricWord {
                start_ms: *ws,
                end_ms,
                text: word.clone(),
            }
        })
        .collect()
}

/// Cleans SoundCloud track titles before querying online lyrics providers.
pub fn clean_lyrics_query(artist: &str, title: &str) -> (String, String) {
    let stripped = strip_noise_brackets(title);
    let trimmed = stripped.trim();
    if let Some((left, right)) = trimmed
        .split_once(" - ")
        .or_else(|| trimmed.split_once(" — "))
    {
        let a = left.trim();
        let t = right.trim();
        if !a.is_empty() && !t.is_empty() {
            return (a.to_string(), t.to_string());
        }
    }
    (artist.trim().to_string(), trimmed.to_string())
}

/// Strips all `(...)` and `[...]` parenthetical tags for fallback lyrics matching.
pub fn strip_all_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth_paren = 0usize;
    let mut depth_brack = 0usize;
    for ch in s.chars() {
        match ch {
            '(' => depth_paren += 1,
            ')' => depth_paren = depth_paren.saturating_sub(1),
            '[' => depth_brack += 1,
            ']' => depth_brack = depth_brack.saturating_sub(1),
            _ if depth_paren == 0 && depth_brack == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_noise_brackets(s: &str) -> String {
    let noise = [
        "slowed",
        "reverb",
        "sped up",
        "edit",
        "remix",
        "free",
        "prod",
        "official",
        "audio",
        "lyrics",
        "bass",
        "boosted",
        "nightcore",
        "original",
        "mix",
    ];
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '(' || ch == '[' {
            let close = if ch == '(' { ')' } else { ']' };
            let mut buf = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == close {
                    closed = true;
                    break;
                }
                buf.push(inner);
            }
            if !closed {
                out.push(ch);
                out.push_str(&buf);
            } else {
                let low = buf.to_lowercase();
                if !noise.iter().any(|kw| low.contains(kw)) {
                    out.push(ch);
                    out.push_str(&buf);
                    out.push(close);
                }
            }
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_lrc_and_interpolates_words() {
        let raw = "[ti:Test]\n[00:10.00] Мы ловим пульс\n[00:14.00] На частоте\n";
        let doc = parse_lrc(raw, "lrclib", 30_000);
        assert!(doc.synced);
        assert_eq!(doc.lines.len(), 2);
        assert_eq!(doc.lines[0].start_ms, 10_000);
        assert_eq!(doc.lines[0].end_ms, 14_000);
        assert_eq!(doc.lines[0].words.len(), 3);
        assert_eq!(doc.active_at(10_100), Some((0, 0)));
        assert_eq!(doc.active_at(13_500), Some((0, 2)));
        assert_eq!(doc.active_at(14_200), Some((1, 0)));
    }

    #[test]
    fn parses_enhanced_word_lrc() {
        let raw = "[00:02.00]<00:02.00>Мы <00:02.50>ловим <00:03.10>пульс\n[00:05.00]Дальше";
        let doc = parse_lrc(raw, "lrclib", 20_000);
        assert_eq!(doc.lines[0].words[1].text, "ловим");
        assert_eq!(doc.lines[0].words[1].start_ms, 2_500);
        assert_eq!(doc.lines[0].words[1].end_ms, 3_100);
        assert_eq!(doc.active_at(2_600), Some((0, 1)));
    }

    #[test]
    fn parses_netease_yrc_word_timings() {
        let raw = "[1000,3000](1000,500,0)Мы (1500,700,0)ловим (2200,800,0)пульс\n";
        let doc = parse_netease_yrc(raw, "netease").unwrap();
        assert_eq!(doc.lines.len(), 1);
        assert_eq!(doc.lines[0].text, "Мы ловим пульс");
        assert_eq!(doc.active_at(1_600), Some((0, 1)));
    }

    #[test]
    fn parses_whisper_stdout_line() {
        let l = parse_whisper_line("[00:01:02.500 --> 00:01:05.250]   Мы ловим пульс").unwrap();
        assert_eq!(l.start_ms, 62_500);
        assert_eq!(l.end_ms, 65_250);
        assert_eq!(l.text, "Мы ловим пульс");
        let short = parse_whisper_line("[01:02.500 --> 01:05.250] Короткий формат").unwrap();
        assert_eq!(short.start_ms, 62_500);
        assert!(parse_whisper_line("[00:00.000 --> 00:02.000] [музыка]").is_none());
    }

    #[test]
    fn strips_netease_credit_lines_and_bom() {
        let raw = "[00:00.00] 作词 : Масленников Никита\n[00:01.00] 作曲 : Someone\n[00:04.00] \u{feff}Я собираю с пола осколки\n";
        let doc = parse_lrc(raw, "netease", 20_000);
        assert_eq!(doc.lines.len(), 1);
        assert_eq!(doc.lines[0].text, "Я собираю с пола осколки");
    }

    #[test]
    fn cleans_soundcloud_titles() {
        let (a, t) = clean_lyrics_query("reupload123", "kora.wav - Ночной сигнал (slowed+reverb)");
        assert_eq!(a, "kora.wav");
        assert_eq!(t, "Ночной сигнал");
    }

    #[test]
    fn auto_time_plain_lyrics_creates_monotonic_timestamps() {
        let plain = parse_lrc(
            "Короткая\nОчень длинная строка для проверки",
            "lrclib",
            30_000,
        );
        assert!(!plain.synced);
        let timed = auto_time_plain_lyrics(&plain, 30_000);
        assert!(timed.synced);
        assert_eq!(timed.source, "user");
        assert_eq!(timed.lines.len(), 2);
        assert!(timed.lines[0].start_ms < timed.lines[1].start_ms);
        assert!(timed.lines[1].end_ms <= 30_000);
        assert!(timed.raw_lrc.starts_with('['));
    }

    #[test]
    fn align_plain_to_whisper_anchors_matching_lines_and_interpolates_gaps() {
        let plain = parse_lrc(
            "первая строка песни\nнеизвестный переход\nтретья финальная строка",
            "lrclib",
            30_000,
        );
        let whisper = vec![
            LyricLine {
                start_ms: 4_000,
                end_ms: 7_000,
                text: "первая строка".into(),
                words: Vec::new(),
            },
            LyricLine {
                start_ms: 14_000,
                end_ms: 18_000,
                text: "третья финальная".into(),
                words: Vec::new(),
            },
        ];
        let aligned = align_plain_to_whisper(&plain, &whisper, 30_000);
        assert!(aligned.synced);
        assert_eq!(aligned.source, "aligned");
        assert_eq!(aligned.lines[0].start_ms, 4_000);
        assert!(aligned.lines[1].start_ms >= 7_000 && aligned.lines[1].start_ms < 14_000);
        assert_eq!(aligned.lines[2].start_ms, 14_000);
    }

    #[test]
    fn parse_lrc_timestamp_ms_handles_common_formats() {
        assert_eq!(parse_lrc_timestamp_ms("01:05.25"), Some(65_250));
        assert_eq!(parse_lrc_timestamp_ms("01:05"), Some(65_000));
        assert_eq!(parse_lrc_timestamp_ms("12.5"), Some(12_500));
        assert_eq!(parse_lrc_timestamp_ms("00:08.123"), Some(8_123));
        assert_eq!(parse_lrc_timestamp_ms("bad"), None);
        assert_eq!(format_lrc_timestamp(65_250), "01:05.25");
    }
}

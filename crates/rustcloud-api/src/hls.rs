//! Minimal HLS playlist (`.m3u8`) helpers used for SoundCloud HLS streams.

use reqwest::Url;

/// Selects the highest-bandwidth variant URI from an HLS master playlist.
///
/// Relative URIs resolve against `base_url`; query strings on the master URL
/// are not inherited (matching standard URL joining).
pub fn parse_m3u8_variant_url(master: &str, base_url: &str) -> Option<String> {
    let base = Url::parse(base_url).ok()?;
    let mut lines = master
        .lines()
        .map(|line| line.trim().trim_start_matches('\u{feff}'))
        .peekable();
    let mut best: Option<(u64, String)> = None;

    while let Some(line) = lines.next() {
        if !line.starts_with("#EXT-X-STREAM-INF") {
            continue;
        }
        let bandwidth = parse_bandwidth(line);
        let Some(uri) = next_uri_line(&mut lines) else {
            break;
        };
        let Ok(resolved) = base.join(uri) else {
            continue;
        };
        let resolved = resolved.to_string();
        match &best {
            Some((best_bw, _)) if *best_bw >= bandwidth => {}
            _ => best = Some((bandwidth, resolved)),
        }
    }

    best.map(|(_, url)| url)
}

fn next_uri_line<'a>(
    lines: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<&'a str> {
    for line in lines.by_ref() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        return Some(line);
    }
    None
}

fn parse_bandwidth(line: &str) -> u64 {
    let Some(idx) = line.find("BANDWIDTH=") else {
        return 0;
    };
    let rest = &line[idx + "BANDWIDTH=".len()..];
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

/// Splits an HLS media playlist into its init map (`#EXT-X-MAP`), media segment URIs,
/// and per-segment `#EXTINF` durations in milliseconds (0 when absent).
pub fn parse_m3u8_manifest_timed(
    media: &str,
    base_url: &str,
) -> (Option<String>, Vec<String>, Vec<u32>) {
    let Ok(base) = Url::parse(base_url) else {
        return (None, Vec::new(), Vec::new());
    };
    let mut init = None;
    let mut segments = Vec::new();
    let mut durations = Vec::new();
    let mut pending_dur_ms = 0u32;
    for raw_line in media.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(uri) = line.strip_prefix("#EXT-X-MAP:")
            && let Some(uri) = extract_uri_attribute(uri)
            && let Ok(resolved) = base.join(uri)
            && init.is_none()
        {
            init = Some(resolved.to_string());
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let num = rest.split(',').next().unwrap_or("").trim();
            if let Ok(secs) = num.parse::<f64>()
                && secs.is_finite()
                && secs > 0.0
            {
                pending_dur_ms = (secs * 1000.0).round() as u32;
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Ok(resolved) = base.join(line) {
            segments.push(resolved.to_string());
            durations.push(pending_dur_ms);
            pending_dur_ms = 0;
        }
    }
    (init, segments, durations)
}

/// Extracts init-map and media segment URIs from an HLS media playlist.
///
/// URIs from `#EXT-X-MAP:URI="..."` are emitted first at their position,
/// followed by media segment lines, all resolved against `base_url`.
pub fn parse_m3u8_segments(media: &str, base_url: &str) -> Vec<String> {
    let Ok(base) = Url::parse(base_url) else {
        return Vec::new();
    };
    let mut segments = Vec::new();
    for raw_line in media.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(uri) = line.strip_prefix("#EXT-X-MAP:")
            && let Some(uri) = extract_uri_attribute(uri)
            && let Ok(resolved) = base.join(uri)
        {
            segments.push(resolved.to_string());
        }
        if line.starts_with('#') {
            continue;
        }
        if let Ok(resolved) = base.join(line) {
            segments.push(resolved.to_string());
        }
    }
    segments
}

fn extract_uri_attribute(input: &str) -> Option<&str> {
    let mut from = 0;
    while from < input.len() {
        let rel = input[from..].find("URI=")?;
        let idx = from + rel;
        let boundary_ok = idx == 0
            || input[..idx]
                .chars()
                .next_back()
                .is_some_and(|ch| ch == ':' || ch == ',' || ch.is_ascii_whitespace());
        if !boundary_ok {
            from = idx + 4;
            continue;
        }
        let mut rest = input[idx + 4..].trim_start();
        if rest.is_empty() {
            return None;
        }
        let first = rest.as_bytes()[0];
        if first == b'"' || first == b'\'' {
            rest = &rest[1..];
            let end = rest.find(first as char)?;
            return Some(&rest[..end]);
        }
        let end = rest
            .find(|ch: char| ch == ',' || ch.is_ascii_whitespace())
            .unwrap_or(rest.len());
        return Some(&rest[..end]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_highest_bandwidth_variant() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=256000\nhigh.m3u8\n";
        assert_eq!(
            parse_m3u8_variant_url(master, "https://cdn.test/playlist/master.m3u8?Policy=abc")
                .as_deref(),
            Some("https://cdn.test/playlist/high.m3u8")
        );
        assert_eq!(
            parse_m3u8_variant_url("#EXTM3U\n", "https://cdn.test/master.m3u8"),
            None
        );
    }

    #[test]
    fn parses_init_map_and_segments() {
        let media = "#EXTM3U\n#EXT-X-MAP:URI=\"https://cdn.test/init.mp4\"\n#EXTINF:10.0,\nseg0.m4s\n#EXTINF:10.0,\n/abs/seg1.m4s\n#EXT-X-ENDLIST\n";
        assert_eq!(
            parse_m3u8_segments(media, "https://cdn.test/dir/media.m3u8"),
            vec![
                "https://cdn.test/init.mp4",
                "https://cdn.test/dir/seg0.m4s",
                "https://cdn.test/abs/seg1.m4s",
            ]
        );
        assert!(parse_m3u8_segments(media, "not a url").is_empty());
    }

    #[test]
    fn extracts_map_uri_with_single_quotes_and_attributes() {
        let line = "#EXT-X-MAP:BYTERANGE=\"10@0\",URI='init.mp4'";
        assert_eq!(extract_uri_attribute(line), Some("init.mp4"));
    }

    #[test]
    fn splits_manifest_into_init_and_media_segments() {
        let media = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\n#EXTINF:4.0,\nseg1.m4s\n";
        let (init, segments, durs) =
            parse_m3u8_manifest_timed(media, "https://cdn.test/dir/media.m3u8");
        assert_eq!(init.as_deref(), Some("https://cdn.test/dir/init.mp4"));
        assert_eq!(
            segments,
            vec![
                "https://cdn.test/dir/seg0.m4s",
                "https://cdn.test/dir/seg1.m4s"
            ]
        );
        assert_eq!(durs, vec![4_000, 4_000]);
    }
}

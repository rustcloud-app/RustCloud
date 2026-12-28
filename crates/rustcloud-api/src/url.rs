//! SoundCloud URL detection and normalization helpers.

use reqwest::Url;

/// Returns `true` when `input` looks like a SoundCloud web URL that can be
/// passed to `/resolve`.
pub fn is_soundcloud_url(input: &str) -> bool {
    normalize_soundcloud_url(input).is_some()
}

/// Normalizes a SoundCloud URL typed or pasted by the user.
///
/// Accepts links with or without a scheme (`https://soundcloud.com/...`,
/// `soundcloud.com/...`, `www.soundcloud.com/...`, `m.soundcloud.com/...`,
/// `on.soundcloud.com/...`) and always returns an `https://` URL with a
/// lowercase host. Returns `None` for non-SoundCloud hosts, bare domains and
/// strings containing whitespace.
pub fn normalize_soundcloud_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let candidate = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https:{rest}")
    } else {
        format!("https://{trimmed}")
    };
    let mut url = Url::parse(&candidate).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let is_soundcloud_host = matches!(
        host.as_str(),
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com"
    );
    if !is_soundcloud_host {
        return None;
    }
    let path = url.path();
    if path.is_empty() || path == "/" {
        return None;
    }
    if url.scheme() != "https" && url.set_scheme("https").is_err() {
        return None;
    }
    Some(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_supported_soundcloud_links() {
        assert_eq!(
            normalize_soundcloud_url("soundcloud.com/kaito-fm/midnight-signal").as_deref(),
            Some("https://soundcloud.com/kaito-fm/midnight-signal")
        );
        assert_eq!(
            normalize_soundcloud_url("  https://www.soundcloud.com/a/b  ").as_deref(),
            Some("https://www.soundcloud.com/a/b")
        );
        assert_eq!(
            normalize_soundcloud_url("http://m.soundcloud.com/a/b").as_deref(),
            Some("https://m.soundcloud.com/a/b")
        );
        assert_eq!(
            normalize_soundcloud_url("on.soundcloud.com/AbCdEf").as_deref(),
            Some("https://on.soundcloud.com/AbCdEf")
        );
        assert_eq!(
            normalize_soundcloud_url("SoundCloud.com/Kaito/track?si=123").as_deref(),
            Some("https://soundcloud.com/Kaito/track?si=123")
        );
    }

    #[test]
    fn rejects_non_soundcloud_and_incomplete_inputs() {
        assert!(!is_soundcloud_url(""));
        assert!(!is_soundcloud_url("soundcloud.com"));
        assert!(!is_soundcloud_url("https://soundcloud.com/"));
        assert!(!is_soundcloud_url("https://example.com/soundcloud.com/a"));
        assert!(!is_soundcloud_url("https://notsoundcloud.com/a"));
        assert!(!is_soundcloud_url("soundcloud.com/a b"));
        assert!(!is_soundcloud_url("just a search query"));
        assert!(!is_soundcloud_url("ftp://soundcloud.com/a"));
        assert!(is_soundcloud_url("https://on.soundcloud.com/abc"));
    }
}

//! Guest `client_id` extraction from the public SoundCloud web bundle and its
//! local on-disk cache.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{ApiError, Result};

const MIN_CLIENT_ID_LEN: usize = 16;
const MAX_CLIENT_ID_LEN: usize = 64;

/// Returns `true` when `value` looks like a SoundCloud public client id.
pub fn is_valid_client_id(value: &str) -> bool {
    let len = value.len();
    (MIN_CLIENT_ID_LEN..=MAX_CLIENT_ID_LEN).contains(&len)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Extracts a `client_id` from SoundCloud HTML or JavaScript.
///
/// Handles the common minified shapes:
/// - `client_id:"<id>"`
/// - `"client_id":"<id>"`
/// - `client_id='<id>'`
/// - `client_id=<id>&...`
///
/// When several candidates are present the most plausible one (32-char
/// alphanumeric) wins.
pub fn extract_client_id(source: &str) -> Option<String> {
    const KEY: &str = "client_id";
    let bytes = source.as_bytes();
    let mut best: Option<(u32, String)> = None;

    for (idx, _) in source.match_indices(KEY) {
        let mut cursor = idx + KEY.len();
        cursor = skip_ascii_whitespace(bytes, cursor);
        // Closing quote of a JSON key: "client_id"
        if matches!(bytes.get(cursor), Some(b'"') | Some(b'\'')) {
            cursor += 1;
            cursor = skip_ascii_whitespace(bytes, cursor);
        }
        // JSON/JS object separator or URL/query/file assignment.
        match bytes.get(cursor) {
            Some(b':') | Some(b'=') => cursor += 1,
            _ => continue,
        }
        cursor = skip_ascii_whitespace(bytes, cursor);
        let quote = match bytes.get(cursor) {
            Some(b'"') | Some(b'\'') => {
                let q = bytes[cursor];
                cursor += 1;
                Some(q)
            }
            _ => None,
        };
        let token_start = cursor;
        while cursor < bytes.len() {
            let b = bytes[cursor];
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                cursor += 1;
            } else {
                break;
            }
        }
        if let Some(q) = quote
            && bytes.get(cursor) != Some(&q)
        {
            continue;
        }
        let token = &source[token_start..cursor];
        if !is_valid_client_id(token) || token == KEY {
            continue;
        }
        let mut score = 0u32;
        if token.len() == 32 {
            score += 4;
        }
        if token.bytes().all(|b| b.is_ascii_alphanumeric()) {
            score += 2;
        }
        score += (token.len().min(64) / 16) as u32;
        let replace = match &best {
            Some((best_score, _)) => score > *best_score,
            None => true,
        };
        if replace {
            best = Some((score, token.to_owned()));
        }
    }

    best.map(|(_, token)| token)
}

/// Alias for [`extract_client_id`] used by the JavaScript bundle parser API.
pub fn extract_client_id_from_js(source: &str) -> Option<String> {
    extract_client_id(source)
}

fn skip_ascii_whitespace(bytes: &[u8], mut cursor: usize) -> usize {
    while let Some(b) = bytes.get(cursor) {
        if b.is_ascii_whitespace() {
            cursor += 1;
        } else {
            break;
        }
    }
    cursor
}

/// Extracts asset script URLs from raw SoundCloud HTML without resolving them.
///
/// Absolute URLs are preserved; relative ones resolve against
/// `https://soundcloud.com/`.
pub fn extract_asset_script_urls(html: &str) -> Vec<String> {
    extract_script_urls(html, "https://soundcloud.com/")
}

/// Extracts script URLs from SoundCloud HTML and resolves them against `base`.
///
/// Both `<script src="...">` and `<link rel="preload" as="script" href="...">`
/// are considered. Only `.js` resources hosted on HTTP(S) are returned.
pub fn extract_script_urls(html: &str, base: &str) -> Vec<String> {
    let base_url = match reqwest::Url::parse(base) {
        Ok(url) => url,
        Err(_) => return Vec::new(),
    };
    let lower = html.to_ascii_lowercase();
    let mut urls: Vec<String> = Vec::new();

    collect_tag_attr(html, &lower, "<script", "src", &base_url, &mut urls);
    collect_tag_attr(html, &lower, "<link", "href", &base_url, &mut urls);

    urls
}

fn collect_tag_attr(
    html: &str,
    lower: &str,
    tag_name: &str,
    attr: &str,
    base_url: &reqwest::Url,
    out: &mut Vec<String>,
) {
    let mut cursor = 0;
    while cursor < lower.len() {
        let Some(rel) = lower[cursor..].find(tag_name) else {
            break;
        };
        let start = cursor + rel;
        let Some(rel_end) = lower[start..].find('>') else {
            break;
        };
        let end = start + rel_end;
        let tag = &html[start..end];
        if let Some(value) = find_attr(tag, attr) {
            let value = decode_attr_entities(value.trim());
            let looks_like_script =
                value.ends_with(".js") || value.contains(".js?") || value.contains(".js#");
            if looks_like_script
                && !value.is_empty()
                && let Ok(joined) = base_url.join(&value)
                && matches!(joined.scheme(), "http" | "https")
            {
                let rendered = joined.into();
                if !out.contains(&rendered) {
                    out.push(rendered);
                }
            }
        }
        cursor = end.saturating_add(1);
    }
}

fn decode_attr_entities(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&quot;", "\"")
}

fn find_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0;
    while from < lower.len() {
        let rel = lower[from..].find(name)?;
        let idx = from + rel;
        let before_ok = idx == 0
            || bytes
                .get(idx - 1)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'<' || *b == b'/');
        let after = idx + name.len();
        let after_ok = bytes
            .get(after)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'=');
        if before_ok && after_ok {
            let mut cursor = skip_ascii_whitespace(bytes, after);
            if bytes.get(cursor) == Some(&b'=') {
                cursor += 1;
                cursor = skip_ascii_whitespace(bytes, cursor);
                let quote = match bytes.get(cursor) {
                    Some(b'"') => Some((b'"', cursor + 1)),
                    Some(b'\'') => Some((b'\'', cursor + 1)),
                    _ => None,
                };
                if let Some((q, value_start)) = quote {
                    let mut value_end = value_start;
                    while value_end < bytes.len() && bytes[value_end] != q {
                        value_end += 1;
                    }
                    return Some(&tag[value_start..value_end]);
                }
                let value_start = cursor;
                let mut value_end = cursor;
                while value_end < bytes.len() {
                    let b = bytes[value_end];
                    if b.is_ascii_whitespace() || b == b'>' || b == b'/' {
                        break;
                    }
                    value_end += 1;
                }
                return Some(&tag[value_start..value_end]);
            }
        }
        from = idx + 1;
    }
    None
}

/// File-backed cache for the guest `client_id`.
#[derive(Debug, Clone)]
pub struct ClientIdCache {
    path: PathBuf,
}

impl ClientIdCache {
    /// Creates a cache pointing at `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the cache file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads a cached client id, rejecting empty or malformed files.
    pub fn load(&self) -> Option<String> {
        let raw = fs::read_to_string(&self.path).ok()?;
        let token = raw.trim();
        is_valid_client_id(token).then(|| token.to_owned())
    }

    /// Persists a client id atomically (`.tmp` + rename).
    pub fn store(&self, client_id: &str) -> Result<()> {
        if !is_valid_client_id(client_id) {
            return Err(ApiError::Cache(
                "refusing to cache a malformed client_id".into(),
            ));
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| ApiError::Cache(format!("create cache dir: {err}")))?;
        }
        let tmp_name = format!(
            "{}.{}.tmp",
            self.path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("client_id.txt"),
            std::process::id()
        );
        let tmp_path = self.path.with_file_name(tmp_name);
        fs::write(&tmp_path, client_id)
            .map_err(|err| ApiError::Cache(format!("write temp cache file: {err}")))?;
        if let Err(first) = fs::rename(&tmp_path, &self.path) {
            // On Windows rename over an existing file can fail; replace it.
            if self.path.exists() {
                let _ = fs::remove_file(&self.path);
                fs::rename(&tmp_path, &self.path).map_err(|err| {
                    let _ = fs::remove_file(&tmp_path);
                    ApiError::Cache(format!("replace cache file: {err} (after {first})"))
                })?;
            } else {
                let _ = fs::remove_file(&tmp_path);
                return Err(ApiError::Cache(format!("rename cache file: {first}")));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "abcdefghijklmnopqrstuvwxyz123456";

    #[test]
    fn validates_client_id_shape() {
        assert!(is_valid_client_id(ID));
        assert!(is_valid_client_id("abc_def-0123456789"));
        assert!(!is_valid_client_id("short"));
        assert!(!is_valid_client_id("has space 0123456789"));
        assert!(!is_valid_client_id(&"a".repeat(80)));
    }

    #[test]
    fn extracts_common_minified_shapes() {
        let samples = [
            format!(r#"window.__sc={{client_id:"{ID}",env:"prod"}}"#),
            format!(r#"{{"client_id":"{ID}","env":"prod"}}"#),
            format!(r#"var cfg={{ client_id : '{ID}' }};"#),
            format!(r#"https://example.test/x.js?client_id={ID}&v=2"#),
        ];
        for sample in samples {
            assert_eq!(extract_client_id(&sample).as_deref(), Some(ID));
        }
    }

    #[test]
    fn ignores_malformed_or_missing_client_ids() {
        assert_eq!(extract_client_id("no key here"), None);
        assert_eq!(extract_client_id(r#"client_id:"" "#), None);
        assert_eq!(extract_client_id(r#"client_id:"too-short""#), None);
        assert_eq!(extract_client_id(r#"client_id:"unterminated"#), None);
    }

    #[test]
    fn prefers_32_char_candidate() {
        let source =
            format!(r#"x={{client_id:"candidate_12345678901234567890"}};y={{client_id:"{ID}"}}"#);
        assert_eq!(extract_client_id(&source).as_deref(), Some(ID));
    }

    #[test]
    fn extracts_script_and_preload_urls() {
        let html = r#"
            <html><head>
            <link rel="preload" as="script" href="/assets/preload-1.js">
            <script crossorigin src="https://a-v2.sndcdn.com/assets/0-abc.js"></script>
            <script src='//a-v2.sndcdn.com/assets/1-def.js'></script>
            <script src="/not-a-script.css"></script>
            <script>inline()</script>
            </head></html>
        "#;
        let urls = extract_script_urls(html, "https://soundcloud.com/");
        assert_eq!(
            urls,
            vec![
                "https://a-v2.sndcdn.com/assets/0-abc.js",
                "https://a-v2.sndcdn.com/assets/1-def.js",
                "https://soundcloud.com/assets/preload-1.js",
            ]
        );
    }

    #[test]
    fn cache_roundtrip_and_rejects_garbage() {
        let dir = std::env::temp_dir().join(format!(
            "rustcloud-api-cache-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = ClientIdCache::new(dir.join("nested").join("client_id.txt"));
        assert_eq!(cache.load(), None);
        assert!(cache.store("bad id").is_err());
        cache.store(ID).expect("cache write must succeed");
        assert_eq!(cache.load().as_deref(), Some(ID));
        fs::write(cache.path(), "garbage").expect("overwrite cache");
        assert_eq!(cache.load(), None);
        let _ = fs::remove_dir_all(&dir);
    }
}

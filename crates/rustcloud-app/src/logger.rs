//! Append-only diagnostic file logger (`%LOCALAPPDATA%\RustCloud\logs\rustcloud.log`).
//! Never writes raw `oauth_token` or `OAuth ...` header values.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn log_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("RustCloud").join("logs").join("rustcloud.log")
}

/// Masks any `OAuth <token>` or `oauth_token=<token>` fragments before persisting.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_owned();
    for marker in ["OAuth ", "oauth_token=", "client_id="] {
        while let Some(pos) = out.find(marker) {
            let start = pos + marker.len();
            let rest = &out[start..];
            let end_rel = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ';'))
                .unwrap_or(rest.len());
            if &out[start..start + end_rel] == "[REDACTED]" {
                break;
            }
            out.replace_range(start..start + end_rel, "[REDACTED]");
        }
    }
    out
}

pub fn log_line(level: &str, scope: &str, message: &str) {
    let _guard = LOG_LOCK.lock().ok();
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let safe = redact_secrets(message);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{ts}] {level} [{scope}] {safe}");
    }
}

pub fn log_info(scope: &str, message: &str) {
    log_line("INFO", scope, message);
}

pub fn log_error(scope: &str, message: &str) {
    log_line("ERROR", scope, message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_secrets_strips_oauth_and_client_id() {
        let raw = "Authorization: OAuth 2-999-secret123 &oauth_token=abc999&client_id=xyz123 end";
        let safe = redact_secrets(raw);
        assert!(!safe.contains("secret123"));
        assert!(!safe.contains("abc999"));
        assert!(!safe.contains("xyz123"));
        assert!(safe.contains("[REDACTED]"));
    }
}

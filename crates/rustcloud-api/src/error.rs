//! API errors with secret-safe formatting.

use std::time::Duration;

use thiserror::Error;

/// Result alias used throughout `rustcloud-api`.
pub type Result<T> = std::result::Result<T, ApiError>;

/// Errors returned by the SoundCloud API client.
///
/// Request URLs (which contain the guest `client_id`) and OAuth tokens are
/// never included in error messages.
#[derive(Debug, Error)]
pub enum ApiError {
    /// Transport-level failure (connection refused, timeout, TLS, ...).
    #[error("network error: {0}")]
    Network(#[source] reqwest::Error),

    /// The API rejected authentication (HTTP 401).
    #[error("unauthorized: invalid or missing SoundCloud credentials")]
    Unauthorized,

    /// The API rejected the request (HTTP 403).
    #[error("forbidden: SoundCloud denied access to this resource")]
    Forbidden,

    /// The requested resource does not exist (HTTP 404).
    #[error("not found: SoundCloud resource does not exist")]
    NotFound,

    /// Rate limit exceeded (HTTP 429).
    #[error("rate limited by SoundCloud")]
    RateLimited {
        /// Value advertised by the `Retry-After` header, when present.
        retry_after: Option<Duration>,
    },

    /// Any other non-success HTTP status.
    #[error("SoundCloud returned HTTP {status}: {message}")]
    Http {
        /// HTTP status code.
        status: u16,
        /// Short, sanitized error message extracted from the response.
        message: String,
    },

    /// The endpoint needs an OAuth token but the client is in guest mode.
    #[error("this operation requires an OAuth token: {0}")]
    TokenRequired(String),

    /// No usable guest `client_id` could be obtained from SoundCloud.
    #[error("could not obtain a SoundCloud client_id: {0}")]
    ClientIdUnavailable(String),

    /// The API returned malformed or unexpected JSON.
    #[error("invalid SoundCloud API response: {0}")]
    InvalidResponse(String),

    /// No playable stream was returned for the requested track/codec.
    #[error("no playable stream available for track {0}")]
    NoStream(u64),

    /// Reading or writing the local client_id cache failed.
    #[error("client_id cache error: {0}")]
    Cache(String),

    /// Invalid client configuration.
    #[error("invalid client configuration: {0}")]
    Config(String),

    /// The request was cancelled through a [`crate::CancellationToken`].
    #[error("request cancelled")]
    Cancelled,
}

impl ApiError {
    /// Wraps a transport error without its URL, so query parameters such as
    /// `client_id` cannot leak into logs.
    pub(crate) fn network(error: reqwest::Error) -> Self {
        Self::Network(error.without_url())
    }
}

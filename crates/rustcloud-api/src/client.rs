//! SoundCloud API v2 HTTP client.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH};
use reqwest::{Method, Url};
use rustcloud_core::{Genre, StreamCodec};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

use crate::cancel::CancellationToken;
use crate::client_id::{ClientIdCache, extract_client_id, extract_script_urls};
use crate::error::{ApiError, Result};
use crate::hls::{parse_m3u8_manifest_timed, parse_m3u8_variant_url};
use crate::models::{
    ApiSelection, ApiStreamEntry, ApiStreamUrl, Charts, Comment, FeedItem, Playlist,
    ResolvedResource, SearchItem, SearchResults, StreamInfo, StreamProtocol, Streams, Track, User,
    Waveform, parse_charts, parse_collection, parse_resolved,
};
use crate::retry::{RetryPolicy, parse_retry_after};

/// Default local cache path for the guest `client_id`.
pub fn default_client_id_cache_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(dir).join("RustCloud").join("client_id.txt");
    }
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("rustcloud").join("client_id.txt");
    }
    if let Some(dir) = std::env::var_os("HOME") {
        return PathBuf::from(dir)
            .join(".cache")
            .join("rustcloud")
            .join("client_id.txt");
    }
    std::env::temp_dir().join("RustCloud").join("client_id.txt")
}

/// Configuration for [`SoundCloudClient`].
///
/// `Debug` redacts the OAuth token.
#[derive(Clone)]
pub struct ClientConfig {
    /// API v2 base URL (`https://api-v2.soundcloud.com`).
    pub api_base_url: String,
    /// Public SoundCloud web base URL used for `client_id` discovery.
    pub web_base_url: String,
    /// Per-request timeout.
    pub timeout: Duration,
    /// Retry/backoff policy.
    pub retry: RetryPolicy,
    /// Maximum number of concurrent in-flight HTTP requests.
    pub max_concurrent_requests: usize,
    /// User-Agent header sent with every request.
    pub user_agent: String,
    /// Optional OAuth token. Moved into the client on construction and never
    /// exposed through `Debug`.
    pub oauth_token: Option<String>,
    /// Optional pre-seeded guest `client_id`.
    pub client_id: Option<String>,
    /// Local cache path for the guest `client_id`; `None` disables the cache.
    pub client_id_cache_path: Option<PathBuf>,
}

/// Default SoundCloud API v2 base URL.
pub const DEFAULT_BASE_URL: &str = "https://api-v2.soundcloud.com";

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            api_base_url: DEFAULT_BASE_URL.into(),
            web_base_url: "https://soundcloud.com/".into(),
            timeout: Duration::from_secs(15),
            retry: RetryPolicy::default(),
            max_concurrent_requests: 6,
            user_agent: format!("RustCloud/{}", env!("CARGO_PKG_VERSION")),
            oauth_token: None,
            client_id: None,
            client_id_cache_path: Some(default_client_id_cache_path()),
        }
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("api_base_url", &self.api_base_url)
            .field("web_base_url", &self.web_base_url)
            .field("timeout", &self.timeout)
            .field("retry", &self.retry)
            .field("max_concurrent_requests", &self.max_concurrent_requests)
            .field("user_agent", &self.user_agent)
            .field(
                "oauth_token",
                &self.oauth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("client_id", &self.client_id)
            .field("client_id_cache_path", &self.client_id_cache_path)
            .finish()
    }
}

impl ClientConfig {
    /// Sets the API and web base URLs.
    pub fn with_base_urls(
        mut self,
        api_base_url: impl Into<String>,
        web_base_url: impl Into<String>,
    ) -> Self {
        self.api_base_url = api_base_url.into();
        self.web_base_url = web_base_url.into();
        self
    }

    /// Sets the per-request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the retry policy.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Sets the maximum concurrent request count.
    pub fn with_max_concurrent_requests(mut self, max: usize) -> Self {
        self.max_concurrent_requests = max.max(1);
        self
    }

    /// Supplies an OAuth token.
    pub fn with_oauth_token(mut self, token: impl Into<String>) -> Self {
        self.oauth_token = Some(token.into());
        self
    }

    /// Supplies a pre-fetched guest `client_id`.
    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = Some(client_id.into());
        self
    }

    /// Overrides the `client_id` cache path (`None` disables disk caching).
    pub fn with_client_id_cache_path(mut self, path: Option<PathBuf>) -> Self {
        self.client_id_cache_path = path;
        self
    }
}

/// Converts a free-form genre into a SoundCloud chart genre URN.
pub fn genre_urn(genre: &str) -> String {
    let trimmed = genre.trim();
    if trimmed.is_empty() {
        return "soundcloud:genres:all-music".into();
    }
    if trimmed.contains(':') {
        return trimmed.to_owned();
    }
    let slug = trimmed.to_ascii_lowercase().replace(' ', "-");
    format!("soundcloud:genres:{slug}")
}

/// Maps the UI [`Genre`] enum to SoundCloud chart genre URNs.
pub const fn core_genre_urn(genre: Genre) -> &'static str {
    match genre {
        Genre::All => "soundcloud:genres:all-music",
        Genre::Electronic => "soundcloud:genres:electronic",
        Genre::Ambient => "soundcloud:genres:ambient",
        Genre::Breakbeat => "soundcloud:genres:breakbeat",
        Genre::LoFi => "soundcloud:genres:lo-fi",
    }
}

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// SoundCloud API v2 client supporting guest (`client_id`) and optional OAuth
/// modes.
pub struct SoundCloudClient {
    http: reqwest::Client,
    config: ClientConfig,
    semaphore: Arc<Semaphore>,
    oauth_token: Arc<RwLock<Option<String>>>,
    client_id: Arc<RwLock<Option<String>>>,
    client_id_refresh: Arc<AsyncMutex<()>>,
    last_error_detail: Arc<RwLock<Option<String>>>,
}

impl Clone for SoundCloudClient {
    fn clone(&self) -> Self {
        Self {
            http: self.http.clone(),
            config: self.config.clone(),
            semaphore: Arc::clone(&self.semaphore),
            oauth_token: Arc::clone(&self.oauth_token),
            client_id: Arc::clone(&self.client_id),
            client_id_refresh: Arc::clone(&self.client_id_refresh),
            last_error_detail: Arc::clone(&self.last_error_detail),
        }
    }
}

impl fmt::Debug for SoundCloudClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token = if self.has_oauth_token() {
            "[REDACTED]"
        } else {
            "None"
        };
        f.debug_struct("SoundCloudClient")
            .field("api_base_url", &self.config.api_base_url)
            .field("oauth_token", &token)
            .field("client_id_cached", &self.cached_client_id().is_some())
            .finish()
    }
}

impl SoundCloudClient {
    /// Creates a client pointing at `base_url` with default configuration.
    ///
    /// The OAuth token starts unset; call [`Self::set_oauth_token`] to enable
    /// authorized requests.
    pub fn new(base_url: impl Into<String>) -> Result<Self> {
        let base_url = base_url.into();
        let mut config = ClientConfig::default();
        if !base_url.trim().is_empty() {
            config.api_base_url = base_url.trim().to_owned();
        }
        Self::with_config(config)
    }

    /// Creates a client from a full [`ClientConfig`].
    pub fn with_config(mut config: ClientConfig) -> Result<Self> {
        let oauth_token = config
            .oauth_token
            .take()
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty());
        let configured_client_id = config
            .client_id
            .take()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        let cached_client_id = configured_client_id.or_else(|| {
            config
                .client_id_cache_path
                .as_ref()
                .and_then(|path| ClientIdCache::new(path.clone()).load())
        });
        if config.max_concurrent_requests == 0 {
            config.max_concurrent_requests = 1;
        }
        let http = reqwest::Client::builder()
            .timeout(config.timeout)
            .user_agent(config.user_agent.clone())
            .build()
            .map_err(ApiError::network)?;
        Ok(Self {
            http,
            semaphore: Arc::new(Semaphore::new(config.max_concurrent_requests)),
            config,
            oauth_token: Arc::new(RwLock::new(oauth_token)),
            client_id: Arc::new(RwLock::new(cached_client_id)),
            client_id_refresh: Arc::new(AsyncMutex::new(())),
            last_error_detail: Arc::new(RwLock::new(None)),
        })
    }

    /// Returns the effective client configuration (tokens removed).
    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// Sets or replaces the OAuth token.
    pub fn set_oauth_token(&self, token: impl Into<String>) {
        let token = token.into();
        let normalized = token.trim().to_owned();
        *write_lock(&self.oauth_token) = (!normalized.is_empty()).then_some(normalized);
    }

    /// Clears the OAuth token, returning to guest mode.
    pub fn clear_oauth_token(&self) {
        *write_lock(&self.oauth_token) = None;
    }

    /// Returns `true` when an OAuth token is configured.
    pub fn has_oauth_token(&self) -> bool {
        read_lock(&self.oauth_token).is_some()
    }

    fn oauth_token(&self) -> Option<String> {
        read_lock(&self.oauth_token).clone()
    }

    /// Returns the currently cached guest `client_id`, without fetching one.
    pub fn cached_client_id(&self) -> Option<String> {
        read_lock(&self.client_id).clone()
    }

    /// Seeds the in-memory guest `client_id` (for example from an existing
    /// local cache) without performing any network request.
    pub fn set_client_id(&self, client_id: impl Into<String>) {
        let normalized = client_id.into().trim().to_owned();
        *write_lock(&self.client_id) = (!normalized.is_empty()).then_some(normalized);
    }

    /// Returns the guest `client_id`, fetching and caching it if necessary.
    pub async fn client_id(&self) -> Result<String> {
        self.ensure_client_id().await
    }

    /// Ensures a usable guest `client_id` is cached, downloading it on demand.
    pub async fn bootstrap_guest_client_id(&self) -> Result<String> {
        self.ensure_client_id().await
    }

    /// Forces a fresh `client_id` download from the SoundCloud web bundle.
    pub async fn refresh_client_id(&self) -> Result<String> {
        let _guard = self.client_id_refresh.lock().await;
        let id = self.fetch_client_id_from_web().await?;
        *write_lock(&self.client_id) = Some(id.clone());
        if let Some(cache) = self.client_id_cache() {
            let _ = cache.store(&id);
        }
        Ok(id)
    }

    fn client_id_cache(&self) -> Option<ClientIdCache> {
        self.config
            .client_id_cache_path
            .as_ref()
            .map(|path| ClientIdCache::new(path.clone()))
    }

    async fn ensure_client_id(&self) -> Result<String> {
        if let Some(id) = self.cached_client_id() {
            return Ok(id);
        }
        let _guard = self.client_id_refresh.lock().await;
        if let Some(id) = self.cached_client_id() {
            return Ok(id);
        }
        if let Some(cache) = self.client_id_cache()
            && let Some(id) = cache.load()
        {
            *write_lock(&self.client_id) = Some(id.clone());
            return Ok(id);
        }
        let id = self.fetch_client_id_from_web().await?;
        *write_lock(&self.client_id) = Some(id.clone());
        if let Some(cache) = self.client_id_cache() {
            let _ = cache.store(&id);
        }
        Ok(id)
    }

    async fn refresh_client_id_after(&self, rejected: &str) -> Result<String> {
        let _guard = self.client_id_refresh.lock().await;
        if let Some(current) = self.cached_client_id()
            && current != rejected
        {
            return Ok(current);
        }
        let id = self.fetch_client_id_from_web().await?;
        *write_lock(&self.client_id) = Some(id.clone());
        if let Some(cache) = self.client_id_cache() {
            let _ = cache.store(&id);
        }
        Ok(id)
    }

    async fn fetch_client_id_from_web(&self) -> Result<String> {
        let base = self.config.web_base_url.clone();
        let html = self
            .fetch_web_text(&base)
            .await
            .map_err(to_client_id_error)?;
        if let Some(id) = extract_client_id(&html) {
            return Ok(id);
        }
        let scripts = extract_script_urls(&html, &base);
        if scripts.is_empty() {
            return Err(ApiError::ClientIdUnavailable(
                "no script bundles found on SoundCloud page".into(),
            ));
        }
        let mut last_error: Option<String> = None;
        for script_url in scripts.into_iter().take(16) {
            match self.fetch_web_text(&script_url).await {
                Ok(script) => {
                    if let Some(id) = extract_client_id(&script) {
                        return Ok(id);
                    }
                }
                Err(err) => last_error = Some(err.to_string()),
            }
        }
        Err(ApiError::ClientIdUnavailable(last_error.unwrap_or_else(
            || "client_id not found in SoundCloud scripts".into(),
        )))
    }

    async fn fetch_web_text(&self, url: &str) -> Result<String> {
        let parsed = Url::parse(url)
            .map_err(|_| ApiError::ClientIdUnavailable("invalid SoundCloud web URL".into()))?;
        let response = self
            .http
            .get(parsed)
            .header(ACCEPT, "text/html,application/javascript;q=0.9,*/*;q=0.8")
            .header(CACHE_CONTROL, "no-cache")
            .send()
            .await
            .map_err(ApiError::network)?;
        let status = response.status();
        if !status.is_success() {
            return Err(ApiError::ClientIdUnavailable(format!(
                "SoundCloud web request returned HTTP {}",
                status.as_u16()
            )));
        }
        response.text().await.map_err(ApiError::network)
    }

    fn build_request_url(
        &self,
        raw: &str,
        query: &[(String, String)],
        client_id: &str,
    ) -> Result<Url> {
        let url_text = if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.to_owned()
        } else {
            format!(
                "{}/{}",
                self.config.api_base_url.trim_end_matches('/'),
                raw.trim_start_matches('/')
            )
        };
        let mut url =
            Url::parse(&url_text).map_err(|_| ApiError::Config("invalid request URL".into()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in query {
                pairs.append_pair(key, value);
            }
            pairs.append_pair("client_id", client_id);
        }
        Ok(url)
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_raw(
        &self,
        method: Method,
        path_or_url: &str,
        query: Vec<(String, String)>,
        body: Option<Value>,
        requires_oauth: bool,
        explicit_token: Option<&str>,
        retry_mode: RetryMode,
        cancel: Option<&CancellationToken>,
    ) -> Result<String> {
        let Some(token) = cancel else {
            return self
                .request_raw_inner(
                    method,
                    path_or_url,
                    query,
                    body,
                    requires_oauth,
                    explicit_token,
                    retry_mode,
                )
                .await;
        };
        if token.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        let future = self.request_raw_inner(
            method,
            path_or_url,
            query,
            body,
            requires_oauth,
            explicit_token,
            retry_mode,
        );
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(ApiError::Cancelled),
            result = future => result,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_raw_inner(
        &self,
        method: Method,
        path_or_url: &str,
        query: Vec<(String, String)>,
        body: Option<Value>,
        requires_oauth: bool,
        explicit_token: Option<&str>,
        retry_mode: RetryMode,
    ) -> Result<String> {
        let token = explicit_token
            .map(str::to_owned)
            .or_else(|| self.oauth_token());
        if requires_oauth && token.is_none() {
            return Err(ApiError::TokenRequired(path_or_url.to_owned()));
        }
        let mut client_id = self.ensure_client_id().await?;
        let mut refreshed_client_id = false;
        let mut attempt = 0u32;
        loop {
            let url = self.build_request_url(path_or_url, &query, &client_id)?;
            let outcome = self
                .execute_once(method.clone(), url, body.as_ref(), token.as_deref())
                .await;
            match outcome {
                AttemptOutcome::Success(text) => return Ok(text),
                AttemptOutcome::Network(error) => {
                    if retry_mode.is_idempotent() && attempt < self.config.retry.max_retries {
                        let delay = self.config.retry.delay_for_attempt(attempt);
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(ApiError::Network(error));
                }
                AttemptOutcome::Http {
                    status,
                    retry_after,
                    message,
                } => {
                    if matches!(status, 401 | 403)
                        && token.is_none()
                        && !refreshed_client_id
                        && let Ok(new_id) = self.refresh_client_id_after(&client_id).await
                    {
                        client_id = new_id;
                        refreshed_client_id = true;
                        continue;
                    }
                    let retryable = status == 429
                        || status == 408
                        || (retry_mode.is_idempotent() && (500..=599).contains(&status));
                    if retryable && attempt < self.config.retry.max_retries {
                        let delay = if status == 429 {
                            retry_after.map_or_else(
                                || self.config.retry.delay_for_attempt(attempt),
                                |delay| self.config.retry.cap(delay),
                            )
                        } else {
                            self.config.retry.delay_for_attempt(attempt)
                        };
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        attempt += 1;
                        continue;
                    }
                    let path_only = path_or_url.split('?').next().unwrap_or(path_or_url);
                    let detail = format!(
                        "{} {} -> HTTP {}: {}",
                        method.as_str(),
                        path_only,
                        status,
                        message.as_deref().unwrap_or("(empty body)")
                    );
                    *write_lock(&self.last_error_detail) = Some(detail);
                    return Err(map_http_error(status, retry_after, message));
                }
            }
        }
    }

    async fn execute_once(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        token: Option<&str>,
    ) -> AttemptOutcome {
        let Ok(_permit) = self.semaphore.acquire().await else {
            return AttemptOutcome::Http {
                status: 503,
                retry_after: None,
                message: Some("request limiter closed".into()),
            };
        };
        let is_empty_write = body.is_none() && matches!(method, Method::PUT | Method::POST);
        let mut request = self.http.request(method, url);
        if let Some(token) = token {
            request = request
                .header(AUTHORIZATION, format!("OAuth {token}"))
                .header(ACCEPT, "application/json; charset=utf-8")
                .header("Origin", "https://soundcloud.com")
                .header("Referer", "https://soundcloud.com/");
        }
        if is_empty_write {
            request = request.header(CONTENT_LENGTH, "0");
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => return AttemptOutcome::Network(error.without_url()),
        };
        let status = response.status();
        let retry_after = parse_retry_after(response.headers());
        let text_result = response.text().await;
        drop(_permit);
        let text = match text_result {
            Ok(text) => text,
            Err(error) => return AttemptOutcome::Network(error.without_url()),
        };
        if status.is_success() {
            return AttemptOutcome::Success(text);
        }
        AttemptOutcome::Http {
            status: status.as_u16(),
            retry_after,
            message: extract_error_message(&text),
        }
    }

    async fn request_value(
        &self,
        path: &str,
        query: Vec<(String, String)>,
        requires_oauth: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<Value> {
        let text = self
            .request_raw(
                Method::GET,
                path,
                query,
                None,
                requires_oauth,
                None,
                RetryMode::Idempotent,
                cancel,
            )
            .await?;
        parse_json(&text)
    }

    async fn request_collection<T: DeserializeOwned>(
        &self,
        path: &str,
        query: Vec<(String, String)>,
        requires_oauth: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<SearchResults<T>> {
        let value = self
            .request_value(path, query, requires_oauth, cancel)
            .await?;
        parse_collection(value)
    }

    // --- Search ---------------------------------------------------------

    /// Searches tracks (`/search/tracks`).
    pub async fn search_tracks(&self, query: &str, limit: usize) -> Result<SearchResults<Track>> {
        self.search_tracks_impl(query, limit, 0, None).await
    }

    /// Searches tracks with an explicit offset (`/search/tracks`).
    pub async fn search_tracks_page(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Track>> {
        self.search_tracks_impl(query, limit, offset, None).await
    }

    /// Cancellable variant of [`Self::search_tracks_page`].
    pub async fn search_tracks_cancellable(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: &CancellationToken,
    ) -> Result<SearchResults<Track>> {
        self.search_tracks_impl(query, limit, offset, Some(cancel))
            .await
    }

    async fn search_tracks_impl(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<SearchResults<Track>> {
        let mut params = vec![("q".to_owned(), query.to_owned())];
        params.extend(paging_query(limit, offset));
        self.request_collection("/search/tracks", params, false, cancel)
            .await
    }

    /// Searches artists/users (`/search/users`).
    pub async fn search_users(&self, query: &str, limit: usize) -> Result<SearchResults<User>> {
        self.search_users_impl(query, limit, 0, None).await
    }

    /// Searches users with an explicit offset (`/search/users`).
    pub async fn search_users_page(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<User>> {
        self.search_users_impl(query, limit, offset, None).await
    }

    /// Cancellable variant of [`Self::search_users_page`].
    pub async fn search_users_cancellable(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: &CancellationToken,
    ) -> Result<SearchResults<User>> {
        self.search_users_impl(query, limit, offset, Some(cancel))
            .await
    }

    async fn search_users_impl(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<SearchResults<User>> {
        let mut params = vec![("q".to_owned(), query.to_owned())];
        params.extend(paging_query(limit, offset));
        self.request_collection("/search/users", params, false, cancel)
            .await
    }

    /// Searches playlists/albums (`/search/playlists`).
    pub async fn search_playlists(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<SearchResults<Playlist>> {
        self.search_playlists_impl(query, limit, 0, None).await
    }

    /// Searches playlists with an explicit offset (`/search/playlists`).
    pub async fn search_playlists_page(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Playlist>> {
        self.search_playlists_impl(query, limit, offset, None).await
    }

    /// Cancellable variant of [`Self::search_playlists_page`].
    pub async fn search_playlists_cancellable(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: &CancellationToken,
    ) -> Result<SearchResults<Playlist>> {
        self.search_playlists_impl(query, limit, offset, Some(cancel))
            .await
    }

    async fn search_playlists_impl(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<SearchResults<Playlist>> {
        let mut params = vec![("q".to_owned(), query.to_owned())];
        params.extend(paging_query(limit, offset));
        self.request_collection("/search/playlists", params, false, cancel)
            .await
    }

    /// Searches mixed results (`/search`).
    pub async fn search(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<SearchItem>> {
        self.search_impl(query, limit, offset, None).await
    }

    /// Cancellable variant of [`Self::search`].
    pub async fn search_cancellable(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: &CancellationToken,
    ) -> Result<SearchResults<SearchItem>> {
        self.search_impl(query, limit, offset, Some(cancel)).await
    }

    async fn search_impl(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<SearchResults<SearchItem>> {
        let mut params = vec![("q".to_owned(), query.to_owned())];
        params.extend(paging_query(limit, offset));
        self.request_collection("/search", params, false, cancel)
            .await
    }

    // --- Charts ---------------------------------------------------------

    /// Fetches charts (`/charts`) for a kind and optional genre.
    pub async fn charts(
        &self,
        kind: &str,
        genre: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Charts> {
        self.charts_impl(kind, genre, limit, offset, None).await
    }

    /// Cancellable variant of [`Self::charts`].
    pub async fn charts_cancellable(
        &self,
        kind: &str,
        genre: Option<&str>,
        limit: usize,
        offset: usize,
        cancel: &CancellationToken,
    ) -> Result<Charts> {
        self.charts_impl(kind, genre, limit, offset, Some(cancel))
            .await
    }

    async fn charts_impl(
        &self,
        kind: &str,
        genre: Option<&str>,
        limit: usize,
        offset: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<Charts> {
        let kind = if kind.trim().is_empty() {
            "trending"
        } else {
            kind.trim()
        };
        let mut params = vec![("kind".to_owned(), kind.to_owned())];
        if let Some(genre) = genre {
            params.push(("genre".to_owned(), genre_urn(genre)));
        }
        params.extend(paging_query(limit, offset));
        let value = self.request_value("/charts", params, false, cancel).await?;
        Ok(parse_charts(&value))
    }

    /// Fetches trending charts.
    pub async fn trending(
        &self,
        genre: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Charts> {
        self.charts("trending", genre, limit, offset).await
    }

    /// Fetches trending tracks as a paged collection, falling back to search if `/charts` returns 404.
    pub async fn trending_tracks(
        &self,
        genre: Option<&str>,
        limit: usize,
    ) -> Result<SearchResults<Track>> {
        match self.charts("trending", genre, limit, 0).await {
            Ok(charts) if !charts.tracks.is_empty() => {
                let total_results = Some(charts.tracks.len() as u64);
                Ok(SearchResults {
                    collection: charts.tracks,
                    total_results,
                    next_href: None,
                })
            }
            Ok(_) | Err(ApiError::NotFound) => {
                self.search_tracks(genre.unwrap_or("trending"), limit).await
            }
            Err(err) => Err(err),
        }
    }

    // --- Tracks, waveforms, comments, streams ---------------------------

    /// Fetches a single track (`/tracks/{id}`).
    pub async fn track(&self, track_id: u64) -> Result<Track> {
        self.track_impl(track_id, None).await
    }

    /// Cancellable variant of [`Self::track`].
    pub async fn track_cancellable(
        &self,
        track_id: u64,
        cancel: &CancellationToken,
    ) -> Result<Track> {
        self.track_impl(track_id, Some(cancel)).await
    }

    async fn track_impl(&self, track_id: u64, cancel: Option<&CancellationToken>) -> Result<Track> {
        let value = self
            .request_value(&format!("/tracks/{track_id}"), Vec::new(), false, cancel)
            .await?;
        parse_value(value, "track")
    }

    /// Resolves a public SoundCloud URL (`/resolve`).
    pub async fn resolve(&self, url: &str) -> Result<ResolvedResource> {
        self.resolve_url(url).await
    }

    /// Resolves a public SoundCloud URL into a track, user or playlist.
    pub async fn resolve_url(&self, url: &str) -> Result<ResolvedResource> {
        let value = self
            .request_value(
                "/resolve",
                vec![("url".to_owned(), url.to_owned())],
                false,
                None,
            )
            .await?;
        parse_resolved(&value)
    }

    /// Loads the waveform JSON referenced by `track.waveform_url`.
    pub async fn waveform(&self, track: &Track) -> Result<Waveform> {
        let url = track.waveform_url.as_deref().ok_or_else(|| {
            ApiError::InvalidResponse("track does not expose a waveform_url".into())
        })?;
        self.waveform_by_url(url).await
    }

    /// Loads a waveform JSON by absolute URL.
    pub async fn waveform_by_url(&self, waveform_url: &str) -> Result<Waveform> {
        self.waveform_by_url_impl(waveform_url, None).await
    }

    /// Compatibility alias for [`Self::waveform_by_url`].
    pub async fn fetch_waveform(&self, waveform_url: &str) -> Result<Waveform> {
        self.waveform_by_url(waveform_url).await
    }

    /// Cancellable variant of [`Self::waveform_by_url`].
    pub async fn waveform_by_url_cancellable(
        &self,
        waveform_url: &str,
        cancel: &CancellationToken,
    ) -> Result<Waveform> {
        self.waveform_by_url_impl(waveform_url, Some(cancel)).await
    }

    async fn waveform_by_url_impl(
        &self,
        waveform_url: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<Waveform> {
        let text = self
            .request_raw(
                Method::GET,
                waveform_url,
                Vec::new(),
                None,
                false,
                None,
                RetryMode::Idempotent,
                cancel,
            )
            .await?;
        let value = parse_json(&text)?;
        Ok(Waveform::from_value(&value))
    }

    /// Fetches a track first, then its waveform JSON.
    pub async fn track_waveform(&self, track_id: u64) -> Result<Waveform> {
        let track = self.track(track_id).await?;
        self.waveform(&track).await
    }

    /// Fetches timed comments for a track (`/tracks/{id}/comments`).
    pub async fn comments(
        &self,
        track_id: u64,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Comment>> {
        self.comments_impl(track_id, limit, offset, None).await
    }

    /// Cancellable variant of [`Self::comments`].
    pub async fn comments_cancellable(
        &self,
        track_id: u64,
        limit: usize,
        offset: usize,
        cancel: &CancellationToken,
    ) -> Result<SearchResults<Comment>> {
        self.comments_impl(track_id, limit, offset, Some(cancel))
            .await
    }

    async fn comments_impl(
        &self,
        track_id: u64,
        limit: usize,
        offset: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<SearchResults<Comment>> {
        let mut params = vec![
            ("threaded".to_owned(), "0".to_owned()),
            ("filter_replies".to_owned(), "0".to_owned()),
            ("sort".to_owned(), "newest".to_owned()),
        ];
        params.extend(paging_query(limit, offset));
        self.request_collection(
            &format!("/tracks/{track_id}/comments"),
            params,
            false,
            cancel,
        )
        .await
    }

    /// Fetches the newest comments for a track.
    pub async fn track_comments(
        &self,
        track_id: u64,
        limit: usize,
    ) -> Result<SearchResults<Comment>> {
        self.comments(track_id, limit, 0).await
    }

    /// Fetches related tracks for a seed track (`/tracks/{id}/related`).
    pub async fn related_tracks(&self, seed_track_id: u64, limit: usize) -> Result<Vec<Track>> {
        let page = self
            .request_collection(
                &format!("/tracks/{seed_track_id}/related"),
                paging_query(limit, 0),
                false,
                None,
            )
            .await?;
        Ok(page.collection)
    }

    /// Fetches up to 200 comments and sorts them by timestamp ascending.
    pub async fn timed_comments(&self, track_id: u64) -> Result<Vec<Comment>> {
        let page = self.comments(track_id, 200, 0).await?;
        let mut comments = page.collection;
        comments.sort_by_key(|comment| comment.timestamp);
        Ok(comments)
    }

    /// Fetches stream variants for a track (`/tracks/{id}/streams`).
    pub async fn streams(&self, track_id: u64) -> Result<Streams> {
        self.streams_impl(track_id, None).await
    }

    /// Cancellable variant of [`Self::streams`].
    pub async fn streams_cancellable(
        &self,
        track_id: u64,
        cancel: &CancellationToken,
    ) -> Result<Streams> {
        self.streams_impl(track_id, Some(cancel)).await
    }

    async fn streams_impl(
        &self,
        track_id: u64,
        cancel: Option<&CancellationToken>,
    ) -> Result<Streams> {
        let value = self
            .request_value(
                &format!("/tracks/{track_id}/streams"),
                Vec::new(),
                false,
                cancel,
            )
            .await?;
        Ok(Streams::from_value(&value))
    }

    /// Picks the best stream for `codec` and resolves it to a media URL.
    ///
    /// Uses `track.media.transcodings` and `/media/...` resolution like the
    /// web client; falls back to `/tracks/{id}/streams` when the track has no
    /// transcodings.
    pub async fn stream_url(&self, track_id: u64, codec: StreamCodec) -> Result<StreamInfo> {
        let track = self.track(track_id).await?;
        if let Some(transcoding) = track.preferred_transcoding(codec == StreamCodec::Opus) {
            let resolved = self.resolve_transcoding(&transcoding.url).await?;
            let protocol = if transcoding.format.protocol.eq_ignore_ascii_case("hls") {
                StreamProtocol::Hls
            } else {
                StreamProtocol::Progressive
            };
            let mime_type = (!transcoding.format.mime_type.is_empty())
                .then(|| transcoding.format.mime_type.clone());
            let quality = (!transcoding.preset.is_empty()).then(|| transcoding.preset.clone());
            let lower = mime_type.as_deref().unwrap_or("").to_ascii_lowercase();
            let stream_codec = if lower.contains("opus") {
                Some(StreamCodec::Opus)
            } else if lower.contains("mpeg") || lower.contains("mp3") {
                Some(StreamCodec::Mp3)
            } else {
                None
            };
            return Ok(StreamInfo {
                url: resolved,
                protocol,
                codec: stream_codec,
                quality,
                mime_type,
            });
        }
        let streams = self.streams(track_id).await?;
        streams
            .select(codec)
            .cloned()
            .ok_or(ApiError::NoStream(track_id))
    }

    /// Resolves a transcoding URL (`/media/transcodings/...`) to a media URL.
    pub async fn resolve_transcoding(&self, transcoding_url: &str) -> Result<String> {
        Ok(self.resolve_stream_url(transcoding_url).await?.url)
    }

    /// Resolves a transcoding URL to a media URL response object.
    pub async fn resolve_stream_url(&self, transcoding_url: &str) -> Result<ApiStreamUrl> {
        let value = self
            .request_value(transcoding_url, Vec::new(), false, None)
            .await?;
        let url = value
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| ApiError::InvalidResponse("transcoding response has no url".into()))?;
        Ok(ApiStreamUrl {
            url,
            mime_type: value
                .get("mime_type")
                .and_then(Value::as_str)
                .map(str::to_owned),
            quality: value
                .get("quality")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    /// Downloads a URL as raw bytes without JSON parsing or appending
    /// `client_id` (used for artwork, media streams and HLS segments).
    pub async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        self.fetch_raw_bytes(url, None).await
    }

    /// Returns the last HTTP error detail (method, path without query, status, body snippet).
    pub fn last_error_detail(&self) -> Option<String> {
        read_lock(&self.last_error_detail).clone()
    }

    /// Fetches a community-curated `.lrc` file for `track_id` from `rustcloud-app/lyrics`.
    pub async fn fetch_community_lrc(
        &self,
        track_id: u64,
        duration_sec: u32,
    ) -> Option<rustcloud_core::LyricsDoc> {
        crate::lyrics::fetch_community_lrc(&self.http, track_id, duration_sec).await
    }

    /// Searches online lyrics sources (`lrclib.net` primary, NetEase public API fallback).
    pub async fn fetch_lyrics(
        &self,
        artist: &str,
        title: &str,
        duration_sec: u32,
    ) -> Option<rustcloud_core::LyricsDoc> {
        crate::lyrics::fetch_online_lyrics(&self.http, artist, title, duration_sec).await
    }

    /// Fetches lyrics strictly from `lrclib.net` (used for resetting local edits).
    pub async fn fetch_lrclib_lyrics(
        &self,
        artist: &str,
        title: &str,
        duration_sec: u32,
    ) -> Option<rustcloud_core::LyricsDoc> {
        crate::lyrics::fetch_lrclib_only(&self.http, artist, title, duration_sec).await
    }

    /// Cancellable variant of [`Self::fetch_bytes`].
    pub async fn fetch_bytes_cancellable(
        &self,
        url: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        self.fetch_raw_bytes(url, Some(cancel)).await
    }

    /// Fetches an HLS playlist and returns `(init_map_url, segment_urls)`.
    ///
    /// Master playlists are resolved to their highest-bandwidth variant first.
    pub async fn fetch_hls_manifest_timed(
        &self,
        url: &str,
    ) -> Result<(Option<String>, Vec<String>, Vec<u32>)> {
        let text = self.fetch_hls_media_playlist(url).await?;
        Ok(parse_m3u8_manifest_timed(&text, url))
    }

    pub async fn fetch_hls_manifest(&self, url: &str) -> Result<(Option<String>, Vec<String>)> {
        let (init, segs, _) = self.fetch_hls_manifest_timed(url).await?;
        Ok((init, segs))
    }

    /// Downloads the init segment plus the first `head_segments` media
    /// segments of an HLS stream, concatenated in playback order.
    pub async fn fetch_hls_head_bytes(&self, url: &str, head_segments: usize) -> Result<Vec<u8>> {
        let (init_url, segments) = self.fetch_hls_manifest(url).await?;
        let mut bytes = Vec::new();
        if let Some(init_url) = init_url {
            bytes.extend(self.fetch_bytes(&init_url).await?);
        }
        for segment in segments.iter().take(head_segments) {
            bytes.extend(self.fetch_bytes(segment).await?);
        }
        Ok(bytes)
    }

    /// Downloads the init segment plus every media segment of an HLS stream.
    pub async fn fetch_hls_audio(&self, url: &str) -> Result<Vec<u8>> {
        let (init_url, segments) = self.fetch_hls_manifest(url).await?;
        let mut bytes = Vec::new();
        if let Some(init_url) = init_url {
            bytes.extend(self.fetch_bytes(&init_url).await?);
        }
        for segment in segments {
            bytes.extend(self.fetch_bytes(&segment).await?);
        }
        Ok(bytes)
    }

    async fn fetch_hls_media_playlist(&self, url: &str) -> Result<String> {
        let text = String::from_utf8(self.fetch_bytes(url).await?)
            .map_err(|_| ApiError::InvalidResponse("HLS playlist is not valid UTF-8".into()))?;
        if text.contains("#EXT-X-STREAM-INF") {
            let variant_url = parse_m3u8_variant_url(&text, url).ok_or_else(|| {
                ApiError::InvalidResponse("HLS master playlist has no variant URI".into())
            })?;
            let variant_text = String::from_utf8(self.fetch_bytes(&variant_url).await?)
                .map_err(|_| ApiError::InvalidResponse("HLS playlist is not valid UTF-8".into()))?;
            return Ok(variant_text);
        }
        Ok(text)
    }

    async fn fetch_raw_bytes(
        &self,
        url_text: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<u8>> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(ApiError::Cancelled);
        }
        let url =
            Url::parse(url_text).map_err(|_| ApiError::Config("invalid request URL".into()))?;
        let token = if self.url_targets_api(&url) {
            self.oauth_token()
        } else {
            None
        };
        let mut attempt = 0u32;
        loop {
            let future = self.fetch_raw_bytes_once(url.clone(), token.as_deref());
            let outcome = if let Some(cancel) = cancel {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(ApiError::Cancelled),
                    result = future => result,
                }
            } else {
                future.await
            };
            match outcome {
                RawOutcome::Success(bytes) => return Ok(bytes),
                RawOutcome::Network(error) => {
                    if attempt < self.config.retry.max_retries {
                        let delay = self.config.retry.delay_for_attempt(attempt);
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(ApiError::Network(error));
                }
                RawOutcome::Http {
                    status,
                    retry_after,
                    message,
                } => {
                    let retryable = status == 429 || status == 408 || (500..=599).contains(&status);
                    if retryable && attempt < self.config.retry.max_retries {
                        let delay = if status == 429 {
                            retry_after.map_or_else(
                                || self.config.retry.delay_for_attempt(attempt),
                                |delay| self.config.retry.cap(delay),
                            )
                        } else {
                            self.config.retry.delay_for_attempt(attempt)
                        };
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(map_http_error(status, retry_after, message));
                }
            }
        }
    }

    async fn fetch_raw_bytes_once(&self, url: Url, token: Option<&str>) -> RawOutcome {
        let Ok(_permit) = self.semaphore.acquire().await else {
            return RawOutcome::Http {
                status: 503,
                retry_after: None,
                message: Some("request limiter closed".into()),
            };
        };
        let mut request = self.http.get(url);
        if let Some(token) = token {
            request = request
                .header(AUTHORIZATION, format!("OAuth {token}"))
                .header("Origin", "https://soundcloud.com")
                .header("Referer", "https://soundcloud.com/");
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => return RawOutcome::Network(error.without_url()),
        };
        let status = response.status();
        let retry_after = parse_retry_after(response.headers());
        if status.is_success() {
            return match response.bytes().await {
                Ok(bytes) => RawOutcome::Success(bytes.to_vec()),
                Err(error) => RawOutcome::Network(error.without_url()),
            };
        }
        let text = response.text().await.unwrap_or_default();
        RawOutcome::Http {
            status: status.as_u16(),
            retry_after,
            message: extract_error_message(&text),
        }
    }

    fn url_targets_api(&self, url: &Url) -> bool {
        let Ok(base) = Url::parse(&self.config.api_base_url) else {
            return false;
        };
        match (url.host_str(), base.host_str()) {
            (Some(host), Some(base_host)) => host.eq_ignore_ascii_case(base_host),
            _ => false,
        }
    }

    // --- OAuth: account, feed, likes, playlists, actions ----------------

    /// Validates the configured OAuth token and returns the current user.
    pub async fn me(&self) -> Result<User> {
        let value = self.request_value("/me", Vec::new(), true, None).await?;
        parse_value(value, "user")
    }

    /// Validates an OAuth token without changing the client's stored token.
    pub async fn validate_oauth_token(&self, token: &str) -> Result<User> {
        let token = token.trim();
        if token.is_empty() {
            return Err(ApiError::TokenRequired("/me".into()));
        }
        let text = self
            .request_raw(
                Method::GET,
                "/me",
                Vec::new(),
                None,
                true,
                Some(token),
                RetryMode::Idempotent,
                None,
            )
            .await?;
        let value = parse_json(&text)?;
        parse_value(value, "user")
    }

    /// Fetches the authenticated user's feed (`/me/feed`).
    pub async fn feed(&self, limit: usize, offset: usize) -> Result<SearchResults<FeedItem>> {
        self.request_collection("/me/feed", paging_query(limit, offset), true, None)
            .await
    }

    /// Fetches a user profile (`/users/{id}`).
    pub async fn user(&self, user_id: u64) -> Result<User> {
        let value = self
            .request_value(&format!("/users/{user_id}"), Vec::new(), false, None)
            .await?;
        parse_value(value, "user")
    }

    /// Fetches tracks uploaded by a user (`/users/{id}/tracks`).
    pub async fn user_tracks(&self, user_id: u64, limit: usize) -> Result<SearchResults<Track>> {
        self.user_tracks_page(user_id, limit, 0).await
    }

    /// Fetches tracks uploaded by a user with an explicit offset.
    pub async fn user_tracks_page(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Track>> {
        self.request_collection(
            &format!("/users/{user_id}/tracks"),
            paging_query(limit, offset),
            false,
            None,
        )
        .await
    }

    /// Fetches playlists of a user (`/users/{id}/playlists`).
    pub async fn user_playlists(
        &self,
        user_id: u64,
        limit: usize,
    ) -> Result<SearchResults<Playlist>> {
        self.user_playlists_page(user_id, limit, 0).await
    }

    /// Fetches playlists of a user with an explicit offset.
    pub async fn user_playlists_page(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Playlist>> {
        self.request_collection(
            &format!("/users/{user_id}/playlists"),
            paging_query(limit, offset),
            false,
            None,
        )
        .await
    }

    /// Fetches tracks liked by a user (`/users/{id}/track_likes`).
    pub async fn user_likes_tracks(&self, user_id: u64, limit: usize) -> Result<Vec<Track>> {
        let value = self
            .request_value(
                &format!("/users/{user_id}/track_likes"),
                paging_query(limit, 0),
                false,
                None,
            )
            .await?;
        Ok(parse_tracks_or_entries(&value, "track"))
    }

    /// Fetches tracks liked by the authenticated user.
    pub async fn me_likes_tracks(&self, limit: usize) -> Result<Vec<Track>> {
        let me = self.me().await?;
        self.user_likes_tracks(me.id, limit).await
    }

    /// Fetches the authenticated user's stream (`/stream`).
    pub async fn me_stream(&self, limit: usize) -> Result<SearchResults<ApiStreamEntry>> {
        self.request_collection("/stream", paging_query(limit, 0), true, None)
            .await
    }

    /// Fetches the authenticated user's play history (`/me/play-history/tracks`).
    pub async fn me_play_history(&self, limit: usize) -> Result<Vec<Track>> {
        let value = self
            .request_value(
                "/me/play-history/tracks",
                paging_query(limit, 0),
                true,
                None,
            )
            .await?;
        Ok(parse_tracks_or_entries(&value, "track"))
    }

    /// Fetches curated mixed selections (`/mixed-selections`).
    pub async fn mixed_selections(&self, limit: usize) -> Result<SearchResults<ApiSelection>> {
        self.request_collection("/mixed-selections", paging_query(limit, 0), false, None)
            .await
    }

    /// Fetches a playlist by numeric id (`/playlists/{id}`).
    pub async fn playlist(&self, playlist_id: u64) -> Result<Playlist> {
        let value = self
            .request_value(
                &format!("/playlists/{playlist_id}"),
                Vec::new(),
                false,
                None,
            )
            .await?;
        parse_value(value, "playlist")
    }

    /// Fetches a system playlist by URN (`/system-playlists/{urn}`).
    pub async fn system_playlist(&self, urn: &str) -> Result<Playlist> {
        let urn = urn.trim();
        if urn.is_empty() {
            return Err(ApiError::Config("system playlist URN is empty".into()));
        }
        let value = self
            .request_value(&format!("/system-playlists/{urn}"), Vec::new(), false, None)
            .await?;
        parse_value(value, "playlist")
    }

    /// Fetches multiple tracks in batches via `GET /tracks?ids=...`.
    pub async fn tracks_by_ids(&self, track_ids: &[u64]) -> Result<Vec<Track>> {
        let mut tracks = Vec::new();
        for chunk in track_ids.chunks(50) {
            if chunk.is_empty() {
                continue;
            }
            let ids = chunk
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let value = self
                .request_value("/tracks", vec![("ids".to_owned(), ids)], false, None)
                .await?;
            tracks.extend(parse_track_list(&value));
        }
        Ok(tracks)
    }

    /// Fetches tracks liked by a user (`/users/{id}/likes`).
    pub async fn likes(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Track>> {
        self.request_collection(
            &format!("/users/{user_id}/likes"),
            paging_query(limit, offset),
            false,
            None,
        )
        .await
    }

    /// Fetches likes of the authenticated user.
    pub async fn my_likes(&self, limit: usize, offset: usize) -> Result<SearchResults<Track>> {
        let me = self.me().await?;
        self.likes(me.id, limit, offset).await
    }

    /// Fetches playlists of the authenticated user.
    pub async fn my_playlists(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<SearchResults<Playlist>> {
        let me = self.me().await?;
        self.user_playlists_page(me.id, limit, offset).await
    }

    /// Fetches playlists of the authenticated user.
    pub async fn me_playlists(&self, limit: usize) -> Result<SearchResults<Playlist>> {
        let me = self.me().await?;
        self.user_playlists(me.id, limit).await
    }

    async fn set_track_like(&self, track_id: u64, liked: bool) -> Result<()> {
        let me = self.me().await?;
        let mut candidates = vec![(
            if liked { Method::PUT } else { Method::DELETE },
            format!("/users/{}/track_likes/{track_id}", me.id),
        )];
        if self.config.api_base_url == DEFAULT_BASE_URL {
            candidates.push((
                if liked { Method::POST } else { Method::DELETE },
                format!("https://api.soundcloud.com/likes/tracks/{track_id}"),
            ));
        }
        let mut last_err = None;
        for (method, path) in candidates {
            match self
                .request_raw(
                    method,
                    &path,
                    Vec::new(),
                    None,
                    true,
                    None,
                    RetryMode::Idempotent,
                    None,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(err @ (ApiError::NotFound | ApiError::Forbidden)) => last_err = Some(err),
                Err(err) => return Err(err),
            }
        }
        Err(last_err.unwrap_or(ApiError::NotFound))
    }

    /// Likes a track (tries v2 `/users/{me.id}/track_likes/{id}`, then v1 `/likes/tracks/{id}`).
    pub async fn like_track(&self, track_id: u64) -> Result<()> {
        self.set_track_like(track_id, true).await
    }

    /// Removes a like from a track (tries v2 `/users/{me.id}/track_likes/{id}`, then v1).
    pub async fn unlike_track(&self, track_id: u64) -> Result<()> {
        self.set_track_like(track_id, false).await
    }

    async fn set_following(&self, method: Method, user_id: u64) -> Result<()> {
        let me = self.me().await?;
        if me.id == user_id {
            return Err(ApiError::Config("cannot follow yourself".into()));
        }
        let mut candidates = vec![
            (
                method.clone(),
                format!("/users/{}/followings/{user_id}", me.id),
            ),
            (method.clone(), format!("/me/followings/{user_id}")),
        ];
        if method == Method::PUT {
            candidates.push((
                Method::POST,
                format!("/users/{}/followings/{user_id}", me.id),
            ));
            candidates.push((Method::POST, format!("/me/followings/{user_id}")));
        }
        if self.config.api_base_url == DEFAULT_BASE_URL {
            candidates.push((
                method.clone(),
                format!("https://api.soundcloud.com/me/followings/{user_id}"),
            ));
        }
        let mut last_err = None;
        let mut diag = Vec::new();
        for (verb, path) in candidates {
            match self
                .request_raw(
                    verb,
                    &path,
                    Vec::new(),
                    None,
                    true,
                    None,
                    RetryMode::Idempotent,
                    None,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(err @ (ApiError::NotFound | ApiError::Forbidden)) => {
                    if let Some(detail) = self.last_error_detail() {
                        diag.push(detail);
                    }
                    last_err = Some(err);
                }
                Err(err) => return Err(err),
            }
        }
        if !diag.is_empty() {
            *write_lock(&self.last_error_detail) = Some(diag.join(" | "));
        }
        Err(last_err.unwrap_or(ApiError::NotFound))
    }

    /// Fetches IDs of users followed by the authenticated account (`/users/{me.id}/followings`).
    pub async fn my_followings_ids(&self, limit: usize) -> Result<Vec<u64>> {
        let me = self.me().await?;
        let page: SearchResults<User> = self
            .request_collection(
                &format!("/users/{}/followings", me.id),
                paging_query(limit.clamp(1, 200), 0),
                true,
                None,
            )
            .await?;
        Ok(page.collection.into_iter().map(|u| u.id).collect())
    }

    /// Follows a user (tries v2 `/users/{me.id}/followings/{id}`, v2 `/me/followings/{id}`, then v1).
    pub async fn follow_user(&self, user_id: u64) -> Result<()> {
        self.set_following(Method::PUT, user_id).await
    }

    /// Unfollows a user (tries v2 `/users/{me.id}/followings/{id}`, v2 `/me/followings/{id}`, then v1).
    pub async fn unfollow_user(&self, user_id: u64) -> Result<()> {
        self.set_following(Method::DELETE, user_id).await
    }

    async fn set_repost(&self, method: Method, track_id: u64) -> Result<()> {
        let mut candidates = vec![
            format!("/me/track_reposts/{track_id}"),
            format!("/e1/me/track_reposts/{track_id}"),
        ];
        if self.config.api_base_url == DEFAULT_BASE_URL {
            candidates.push(format!(
                "https://api.soundcloud.com/e1/me/track_reposts/{track_id}"
            ));
        }
        let mut last_err = None;
        let mut diag = Vec::new();
        for path in candidates {
            match self
                .request_raw(
                    method.clone(),
                    &path,
                    Vec::new(),
                    None,
                    true,
                    None,
                    RetryMode::Idempotent,
                    None,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(err @ (ApiError::NotFound | ApiError::Forbidden)) => {
                    if let Some(detail) = self.last_error_detail() {
                        diag.push(detail);
                    }
                    last_err = Some(err);
                }
                Err(err) => return Err(err),
            }
        }
        if !diag.is_empty() {
            *write_lock(&self.last_error_detail) = Some(diag.join(" | "));
        }
        Err(last_err.unwrap_or(ApiError::NotFound))
    }

    /// Reposts a track (`PUT /me/track_reposts/{id}` with v1 fallback).
    pub async fn repost_track(&self, track_id: u64) -> Result<()> {
        self.set_repost(Method::PUT, track_id).await
    }

    /// Removes a repost from a track (`DELETE /me/track_reposts/{id}` with v1 fallback).
    pub async fn unrepost_track(&self, track_id: u64) -> Result<()> {
        self.set_repost(Method::DELETE, track_id).await
    }

    /// Posts a timed comment on a track (`POST /tracks/{id}/comments`).
    pub async fn comment(
        &self,
        track_id: u64,
        body: &str,
        timestamp_ms: Option<u64>,
    ) -> Result<Comment> {
        let mut fields = serde_json::Map::new();
        fields.insert("body".into(), Value::String(body.to_owned()));
        if let Some(timestamp_ms) = timestamp_ms {
            fields.insert("timestamp".into(), json!(timestamp_ms));
        }
        let payload = json!({ "comment": Value::Object(fields) });
        let text = self
            .request_raw(
                Method::POST,
                &format!("/tracks/{track_id}/comments"),
                Vec::new(),
                Some(payload),
                true,
                None,
                RetryMode::NonIdempotent,
                None,
            )
            .await?;
        let value = parse_json(&text)?;
        parse_value(value, "comment")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetryMode {
    Idempotent,
    NonIdempotent,
}

impl RetryMode {
    const fn is_idempotent(self) -> bool {
        matches!(self, Self::Idempotent)
    }
}

enum AttemptOutcome {
    Success(String),
    Http {
        status: u16,
        retry_after: Option<Duration>,
        message: Option<String>,
    },
    Network(reqwest::Error),
}

enum RawOutcome {
    Success(Vec<u8>),
    Http {
        status: u16,
        retry_after: Option<Duration>,
        message: Option<String>,
    },
    Network(reqwest::Error),
}

fn parse_track_list(value: &Value) -> Vec<Track> {
    let items = match value {
        Value::Array(items) => items.as_slice(),
        Value::Object(map) => map
            .get("collection")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        _ => &[],
    };
    items
        .iter()
        .filter(|item| !item.is_null())
        .filter_map(|item| serde_json::from_value::<Track>(item.clone()).ok())
        .collect()
}

fn parse_tracks_or_entries(value: &Value, key: &str) -> Vec<Track> {
    let items = match value {
        Value::Array(items) => items.as_slice(),
        Value::Object(map) => map
            .get("collection")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        _ => &[],
    };
    items
        .iter()
        .filter(|item| !item.is_null())
        .filter_map(|item| {
            if let Some(nested) = item.get(key).filter(|nested| nested.is_object()) {
                return serde_json::from_value::<Track>(nested.clone()).ok();
            }
            if item.get(key).is_some() {
                return None;
            }
            serde_json::from_value::<Track>(item.clone()).ok()
        })
        .collect()
}

fn paging_query(limit: usize, offset: usize) -> Vec<(String, String)> {
    let limit = limit.clamp(1, 200);
    vec![
        ("limit".to_owned(), limit.to_string()),
        ("offset".to_owned(), offset.to_string()),
        ("linked_partitioning".to_owned(), "1".to_owned()),
    ]
}

fn parse_json(text: &str) -> Result<Value> {
    serde_json::from_str(text)
        .map_err(|err| ApiError::InvalidResponse(format!("malformed JSON: {err}")))
}

fn parse_value<T: DeserializeOwned>(value: Value, what: &str) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|err| ApiError::InvalidResponse(format!("invalid {what} response: {err}")))
}

fn to_client_id_error(error: ApiError) -> ApiError {
    match error {
        ApiError::ClientIdUnavailable(_) => error,
        other => ApiError::ClientIdUnavailable(other.to_string()),
    }
}

fn map_http_error(status: u16, retry_after: Option<Duration>, message: Option<String>) -> ApiError {
    match status {
        401 => ApiError::Unauthorized,
        403 => ApiError::Forbidden,
        404 => ApiError::NotFound,
        429 => ApiError::RateLimited { retry_after },
        _ => ApiError::Http {
            status,
            message: message.unwrap_or_else(|| "request failed".into()),
        },
    }
}

fn extract_error_message(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && let Some(message) = json_error_message(&value)
    {
        return Some(truncate_message(&message));
    }
    Some(truncate_message(trimmed))
}

fn json_error_message(value: &Value) -> Option<String> {
    if let Some(errors) = value.get("errors").and_then(Value::as_array) {
        let joined = errors
            .iter()
            .filter_map(|error| {
                error
                    .get("error_message")
                    .and_then(Value::as_str)
                    .or_else(|| error.as_str())
            })
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    for key in ["error_message", "message", "error_description", "error"] {
        if let Some(message) = value.get(key).and_then(Value::as_str)
            && !message.is_empty()
        {
            return Some(message.to_owned());
        }
    }
    None
}

fn truncate_message(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_urn_normalizes_names() {
        assert_eq!(genre_urn(""), "soundcloud:genres:all-music");
        assert_eq!(genre_urn("Electronic"), "soundcloud:genres:electronic");
        assert_eq!(genre_urn("Lo-Fi"), "soundcloud:genres:lo-fi");
        assert_eq!(
            genre_urn("soundcloud:genres:ambient"),
            "soundcloud:genres:ambient"
        );
        assert_eq!(core_genre_urn(Genre::All), "soundcloud:genres:all-music");
        assert_eq!(core_genre_urn(Genre::LoFi), "soundcloud:genres:lo-fi");
    }

    #[test]
    fn config_debug_redacts_oauth_token() {
        let config = ClientConfig::default().with_oauth_token("super-secret-token");
        let rendered = format!("{config:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("super-secret-token"));
    }

    #[test]
    fn paging_query_clamps_limit() {
        let query = paging_query(0, 10);
        assert_eq!(query[0], ("limit".to_owned(), "1".to_owned()));
        assert_eq!(query[1], ("offset".to_owned(), "10".to_owned()));
        assert_eq!(query[2], ("linked_partitioning".to_owned(), "1".to_owned()));
        assert_eq!(paging_query(500, 0)[0].1, "200");
    }

    #[test]
    fn extracts_soundcloud_error_messages() {
        let value =
            json!({"errors": [{"error_message": "bad client"}, {"error_message": "retry"}]});
        assert_eq!(
            extract_error_message(&value.to_string()).as_deref(),
            Some("bad client; retry")
        );
        assert_eq!(
            extract_error_message(r#"{"error_description":"nope"}"#).as_deref(),
            Some("nope")
        );
        assert_eq!(extract_error_message("  "), None);
        assert_eq!(
            extract_error_message("plain\nmessage").as_deref(),
            Some("plain message")
        );
    }

    #[test]
    fn maps_http_statuses() {
        assert!(matches!(
            map_http_error(401, None, None),
            ApiError::Unauthorized
        ));
        assert!(matches!(
            map_http_error(403, None, None),
            ApiError::Forbidden
        ));
        assert!(matches!(
            map_http_error(404, None, None),
            ApiError::NotFound
        ));
        assert!(matches!(
            map_http_error(429, Some(Duration::from_secs(2)), None),
            ApiError::RateLimited {
                retry_after: Some(delay)
            } if delay == Duration::from_secs(2)
        ));
        assert!(matches!(
            map_http_error(418, None, Some("teapot".into())),
            ApiError::Http { status: 418, message } if message == "teapot"
        ));
    }
}

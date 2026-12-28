//! Provider abstraction for dependency injection and mockable UI/tests.

use std::future::Future;

use rustcloud_core::StreamCodec;

use crate::client::SoundCloudClient;
use crate::error::Result;
use crate::models::{
    Charts, Comment, FeedItem, Playlist, SearchItem, SearchResults, StreamInfo, Streams, Track,
    User, Waveform,
};

/// High-level music API used by the app layer.
///
/// The trait mirrors the SoundCloud v2 client methods while remaining easy to
/// replace with a fixture-backed fake in tests.
pub trait MusicProvider: Send + Sync {
    /// Searches tracks.
    fn search_tracks<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Track>>> + Send + 'a;

    /// Searches users/artists.
    fn search_users<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<User>>> + Send + 'a;

    /// Searches playlists.
    fn search_playlists<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Playlist>>> + Send + 'a;

    /// Searches all result kinds.
    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<SearchItem>>> + Send + 'a;

    /// Fetches trending charts.
    fn trending<'a>(
        &'a self,
        genre: Option<&'a str>,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<Charts>> + Send + 'a;

    /// Fetches a single track.
    fn track(&self, track_id: u64) -> impl Future<Output = Result<Track>> + Send + '_;

    /// Loads a track's waveform.
    fn waveform<'a>(
        &'a self,
        track: &'a Track,
    ) -> impl Future<Output = Result<Waveform>> + Send + 'a;

    /// Loads a waveform from an absolute URL.
    fn waveform_by_url<'a>(
        &'a self,
        waveform_url: &'a str,
    ) -> impl Future<Output = Result<Waveform>> + Send + 'a;

    /// Fetches comments for a track.
    fn comments(
        &self,
        track_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Comment>>> + Send + '_;

    /// Fetches comments sorted by timestamp.
    fn timed_comments(
        &self,
        track_id: u64,
    ) -> impl Future<Output = Result<Vec<Comment>>> + Send + '_;

    /// Fetches stream variants for a track.
    fn streams(&self, track_id: u64) -> impl Future<Output = Result<Streams>> + Send + '_;

    /// Selects the best stream for a codec.
    fn stream_url(
        &self,
        track_id: u64,
        codec: StreamCodec,
    ) -> impl Future<Output = Result<StreamInfo>> + Send + '_;

    /// Fetches the authenticated user.
    fn me(&self) -> impl Future<Output = Result<User>> + Send + '_;

    /// Fetches the authenticated feed.
    fn feed(
        &self,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<FeedItem>>> + Send + '_;

    /// Fetches a user profile.
    fn user(&self, user_id: u64) -> impl Future<Output = Result<User>> + Send + '_;

    /// Fetches tracks uploaded by a user.
    fn user_tracks(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Track>>> + Send + '_;

    /// Fetches playlists of a user.
    fn user_playlists(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Playlist>>> + Send + '_;

    /// Fetches a user's liked tracks.
    fn likes(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Track>>> + Send + '_;

    /// Likes a track.
    fn like_track(&self, track_id: u64) -> impl Future<Output = Result<()>> + Send + '_;

    /// Removes a like from a track.
    fn unlike_track(&self, track_id: u64) -> impl Future<Output = Result<()>> + Send + '_;

    /// Follows a user.
    fn follow_user(&self, user_id: u64) -> impl Future<Output = Result<()>> + Send + '_;

    /// Unfollows a user.
    fn unfollow_user(&self, user_id: u64) -> impl Future<Output = Result<()>> + Send + '_;

    /// Posts a comment on a track.
    fn comment<'a>(
        &'a self,
        track_id: u64,
        body: &'a str,
        timestamp_ms: Option<u64>,
    ) -> impl Future<Output = Result<Comment>> + Send + 'a;
}

#[allow(clippy::manual_async_fn)]
impl MusicProvider for SoundCloudClient {
    fn search_tracks<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Track>>> + Send + 'a {
        async move { SoundCloudClient::search_tracks_page(self, query, limit, offset).await }
    }

    fn search_users<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<User>>> + Send + 'a {
        async move { SoundCloudClient::search_users_page(self, query, limit, offset).await }
    }

    fn search_playlists<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Playlist>>> + Send + 'a {
        async move { SoundCloudClient::search_playlists_page(self, query, limit, offset).await }
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<SearchItem>>> + Send + 'a {
        async move { SoundCloudClient::search(self, query, limit, offset).await }
    }

    fn trending<'a>(
        &'a self,
        genre: Option<&'a str>,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<Charts>> + Send + 'a {
        async move { SoundCloudClient::trending(self, genre, limit, offset).await }
    }

    fn track(&self, track_id: u64) -> impl Future<Output = Result<Track>> + Send + '_ {
        async move { SoundCloudClient::track(self, track_id).await }
    }

    fn waveform<'a>(
        &'a self,
        track: &'a Track,
    ) -> impl Future<Output = Result<Waveform>> + Send + 'a {
        async move { SoundCloudClient::waveform(self, track).await }
    }

    fn waveform_by_url<'a>(
        &'a self,
        waveform_url: &'a str,
    ) -> impl Future<Output = Result<Waveform>> + Send + 'a {
        async move { SoundCloudClient::waveform_by_url(self, waveform_url).await }
    }

    fn comments(
        &self,
        track_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Comment>>> + Send + '_ {
        async move { SoundCloudClient::comments(self, track_id, limit, offset).await }
    }

    fn timed_comments(
        &self,
        track_id: u64,
    ) -> impl Future<Output = Result<Vec<Comment>>> + Send + '_ {
        async move { SoundCloudClient::timed_comments(self, track_id).await }
    }

    fn streams(&self, track_id: u64) -> impl Future<Output = Result<Streams>> + Send + '_ {
        async move { SoundCloudClient::streams(self, track_id).await }
    }

    fn stream_url(
        &self,
        track_id: u64,
        codec: StreamCodec,
    ) -> impl Future<Output = Result<StreamInfo>> + Send + '_ {
        async move { SoundCloudClient::stream_url(self, track_id, codec).await }
    }

    fn me(&self) -> impl Future<Output = Result<User>> + Send + '_ {
        async move { SoundCloudClient::me(self).await }
    }

    fn feed(
        &self,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<FeedItem>>> + Send + '_ {
        async move { SoundCloudClient::feed(self, limit, offset).await }
    }

    fn user(&self, user_id: u64) -> impl Future<Output = Result<User>> + Send + '_ {
        async move { SoundCloudClient::user(self, user_id).await }
    }

    fn user_tracks(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Track>>> + Send + '_ {
        async move { SoundCloudClient::user_tracks_page(self, user_id, limit, offset).await }
    }

    fn user_playlists(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Playlist>>> + Send + '_ {
        async move { SoundCloudClient::user_playlists_page(self, user_id, limit, offset).await }
    }

    fn likes(
        &self,
        user_id: u64,
        limit: usize,
        offset: usize,
    ) -> impl Future<Output = Result<SearchResults<Track>>> + Send + '_ {
        async move { SoundCloudClient::likes(self, user_id, limit, offset).await }
    }

    fn like_track(&self, track_id: u64) -> impl Future<Output = Result<()>> + Send + '_ {
        async move { SoundCloudClient::like_track(self, track_id).await }
    }

    fn unlike_track(&self, track_id: u64) -> impl Future<Output = Result<()>> + Send + '_ {
        async move { SoundCloudClient::unlike_track(self, track_id).await }
    }

    fn follow_user(&self, user_id: u64) -> impl Future<Output = Result<()>> + Send + '_ {
        async move { SoundCloudClient::follow_user(self, user_id).await }
    }

    fn unfollow_user(&self, user_id: u64) -> impl Future<Output = Result<()>> + Send + '_ {
        async move { SoundCloudClient::unfollow_user(self, user_id).await }
    }

    fn comment<'a>(
        &'a self,
        track_id: u64,
        body: &'a str,
        timestamp_ms: Option<u64>,
    ) -> impl Future<Output = Result<Comment>> + Send + 'a {
        async move { SoundCloudClient::comment(self, track_id, body, timestamp_ms).await }
    }
}

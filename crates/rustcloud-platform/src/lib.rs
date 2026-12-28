//! OS media integration layer (Windows SMTC + background global media hotkeys).
//! Linux (MPRIS) and macOS (`MPNowPlayingInfoCenter`) adapters can implement the same interface.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformMediaEvent {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaMetadata {
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[cfg(target_os = "windows")]
mod windows_media;

/// Handle to the background SMTC + global hotkey thread.
/// Dropping the handle unregisters hotkeys and stops the Win32 message pump.
pub struct MediaBridge {
    #[cfg(target_os = "windows")]
    inner: windows_media::WindowsMediaBridge,
}

impl MediaBridge {
    /// Starts the platform media bridge. Calls `on_event` from the helper thread
    /// whenever a global media key or SMTC button fires.
    pub fn start(on_event: impl Fn(PlatformMediaEvent) + Send + Sync + 'static) -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            windows_media::WindowsMediaBridge::start(on_event).map(|inner| Self { inner })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = on_event;
            None
        }
    }

    /// Updates now-playing metadata and playback status shown in Windows SMTC.
    pub fn set_metadata(&self, meta: MediaMetadata) {
        #[cfg(target_os = "windows")]
        self.inner.set_metadata(meta);
        #[cfg(not(target_os = "windows"))]
        let _ = meta;
    }

    /// Enables or disables global hardware media hotkeys.
    pub fn set_hotkeys_enabled(&self, enabled: bool) {
        #[cfg(target_os = "windows")]
        self.inner.set_hotkeys_enabled(enabled);
        #[cfg(not(target_os = "windows"))]
        let _ = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_default_is_empty_and_paused() {
        let meta = MediaMetadata::default();
        assert!(meta.title.is_empty());
        assert!(meta.artist.is_empty());
        assert!(!meta.playing);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_bridge_starts_updates_and_drops_cleanly() {
        let bridge = MediaBridge::start(|_| {}).expect("windows media bridge starts");
        bridge.set_metadata(MediaMetadata {
            title: "Test Track".to_owned(),
            artist: "Test Artist".to_owned(),
            playing: true,
        });
        bridge.set_hotkeys_enabled(false);
        bridge.set_hotkeys_enabled(true);
        drop(bridge);
    }
}

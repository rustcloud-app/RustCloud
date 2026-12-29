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

/// Cross-process single-instance lock backed by a named Windows mutex.
/// Holding the guard keeps the lock; dropping it releases the handle.
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    handle: windows::Win32::Foundation::HANDLE,
}

impl SingleInstanceGuard {
    /// Attempts to become the sole running instance for `mutex_name`.
    /// Returns `None` if another instance already holds the mutex (and tries to focus `window_title`).
    pub fn acquire(mutex_name: &str, window_title: &str) -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
            use windows::Win32::System::Threading::CreateMutexW;
            use windows::Win32::UI::WindowsAndMessaging::{
                FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow,
            };
            use windows::core::HSTRING;

            let name = HSTRING::from(mutex_name);
            let handle = unsafe { CreateMutexW(None, false, &name) }.ok()?;
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(handle);
                    if !window_title.is_empty() {
                        let title = HSTRING::from(window_title);
                        if let Ok(hwnd) = FindWindowW(None, &title)
                            && !hwnd.0.is_null()
                        {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                            let _ = SetForegroundWindow(hwnd);
                        }
                    }
                }
                return None;
            }
            Some(Self { handle })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (mutex_name, window_title);
            Some(Self {})
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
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

    #[cfg(target_os = "windows")]
    #[test]
    fn single_instance_guard_blocks_second_acquire_until_dropped() {
        let name = format!("Local\\RustCloudTestMutex_{}", std::process::id());
        let first = SingleInstanceGuard::acquire(&name, "");
        assert!(first.is_some());
        let second = SingleInstanceGuard::acquire(&name, "");
        assert!(second.is_none());
        drop(first);
        let third = SingleInstanceGuard::acquire(&name, "");
        assert!(third.is_some());
    }
}

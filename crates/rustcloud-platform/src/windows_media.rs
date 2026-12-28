//! Windows System Media Transport Controls (SMTC) and global `RegisterHotKey` media keys.
//! Runs on a dedicated thread with an invisible tool window so it works while unfocused or in tray.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use windows::Foundation::TypedEventHandler;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, WM_APP, WM_DESTROY, WM_HOTKEY,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, factory, w};

use crate::{MediaMetadata, PlatformMediaEvent};

const HK_PLAY_PAUSE: i32 = 1;
const HK_NEXT: i32 = 2;
const HK_PREV: i32 = 3;
const HK_STOP: i32 = 4;

const WM_UPDATE_META: u32 = WM_APP + 10;
const WM_SET_HOTKEYS: u32 = WM_APP + 11;
const WM_SHUTDOWN: u32 = WM_APP + 12;

enum Cmd {
    Meta(MediaMetadata),
    Hotkeys(bool),
}

pub struct WindowsMediaBridge {
    hwnd: isize,
    cmd_tx: mpsc::Sender<Cmd>,
    join: Option<JoinHandle<()>>,
}

impl WindowsMediaBridge {
    pub fn start(on_event: impl Fn(PlatformMediaEvent) + Send + Sync + 'static) -> Option<Self> {
        let cb: Arc<dyn Fn(PlatformMediaEvent) + Send + Sync> = Arc::new(on_event);
        let (ready_tx, ready_rx) = mpsc::channel::<Option<isize>>();
        let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
        let hotkeys_enabled = Arc::new(AtomicBool::new(true));
        let hk_flag = Arc::clone(&hotkeys_enabled);

        let join = thread::Builder::new()
            .name("rustcloud-smtc".into())
            .spawn(move || run_loop(cb, cmd_rx, hk_flag, ready_tx))
            .ok()?;

        let hwnd = ready_rx.recv().ok().flatten()?;
        Some(Self {
            hwnd,
            cmd_tx,
            join: Some(join),
        })
    }

    pub fn set_metadata(&self, meta: MediaMetadata) {
        if self.cmd_tx.send(Cmd::Meta(meta)).is_ok() {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    WM_UPDATE_META,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn set_hotkeys_enabled(&self, enabled: bool) {
        if self.cmd_tx.send(Cmd::Hotkeys(enabled)).is_ok() {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    WM_SET_HOTKEYS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

impl Drop for WindowsMediaBridge {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut _)),
                WM_SHUTDOWN,
                WPARAM(0),
                LPARAM(0),
            );
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn register_media_hotkeys(hwnd: HWND) {
    let mods = HOT_KEY_MODIFIERS(MOD_NOREPEAT.0);
    unsafe {
        let _ = RegisterHotKey(
            Some(hwnd),
            HK_PLAY_PAUSE,
            mods,
            u32::from(VK_MEDIA_PLAY_PAUSE.0),
        );
        let _ = RegisterHotKey(Some(hwnd), HK_NEXT, mods, u32::from(VK_MEDIA_NEXT_TRACK.0));
        let _ = RegisterHotKey(Some(hwnd), HK_PREV, mods, u32::from(VK_MEDIA_PREV_TRACK.0));
        let _ = RegisterHotKey(Some(hwnd), HK_STOP, mods, u32::from(VK_MEDIA_STOP.0));
    }
}

fn unregister_media_hotkeys(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HK_PLAY_PAUSE);
        let _ = UnregisterHotKey(Some(hwnd), HK_NEXT);
        let _ = UnregisterHotKey(Some(hwnd), HK_PREV);
        let _ = UnregisterHotKey(Some(hwnd), HK_STOP);
    }
}

fn init_smtc(
    hwnd: HWND,
    cb: Arc<dyn Fn(PlatformMediaEvent) + Send + Sync>,
) -> Option<(SystemMediaTransportControls, i64)> {
    let interop =
        factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>().ok()?;
    let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd).ok()? };
    let _ = smtc.SetIsEnabled(true);
    let _ = smtc.SetIsPlayEnabled(true);
    let _ = smtc.SetIsPauseEnabled(true);
    let _ = smtc.SetIsNextEnabled(true);
    let _ = smtc.SetIsPreviousEnabled(true);
    let _ = smtc.SetIsStopEnabled(true);
    let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Paused);

    let handler = TypedEventHandler::<
        SystemMediaTransportControls,
        SystemMediaTransportControlsButtonPressedEventArgs,
    >::new(move |_, args| {
        if let Some(args) = args.as_ref()
            && let Ok(btn) = args.Button()
        {
            let ev = match btn {
                SystemMediaTransportControlsButton::Play => Some(PlatformMediaEvent::Play),
                SystemMediaTransportControlsButton::Pause => Some(PlatformMediaEvent::Pause),
                SystemMediaTransportControlsButton::Next => Some(PlatformMediaEvent::Next),
                SystemMediaTransportControlsButton::Previous => Some(PlatformMediaEvent::Previous),
                SystemMediaTransportControlsButton::Stop => Some(PlatformMediaEvent::Stop),
                _ => None,
            };
            if let Some(ev) = ev {
                cb(ev);
            }
        }
        Ok(())
    });
    let token = smtc.ButtonPressed(&handler).ok()?;
    Some((smtc, token))
}

fn apply_metadata(smtc: &SystemMediaTransportControls, meta: &MediaMetadata) {
    let status = if meta.playing {
        MediaPlaybackStatus::Playing
    } else {
        MediaPlaybackStatus::Paused
    };
    let _ = smtc.SetPlaybackStatus(status);
    if let Ok(updater) = smtc.DisplayUpdater() {
        let _ = updater.SetType(MediaPlaybackType::Music);
        if let Ok(music) = updater.MusicProperties() {
            let _ = music.SetTitle(&HSTRING::from(meta.title.as_str()));
            let _ = music.SetArtist(&HSTRING::from(meta.artist.as_str()));
        }
        let _ = updater.Update();
    }
}

fn run_loop(
    cb: Arc<dyn Fn(PlatformMediaEvent) + Send + Sync>,
    cmd_rx: mpsc::Receiver<Cmd>,
    hk_enabled: Arc<AtomicBool>,
    ready_tx: mpsc::Sender<Option<isize>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let class_name = w!("RustCloudMediaBridgeWindow");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("RustCloud"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    } {
        Ok(h) if !h.0.is_null() => h,
        _ => {
            let _ = ready_tx.send(None);
            unsafe { CoUninitialize() };
            return;
        }
    };

    register_media_hotkeys(hwnd);
    let smtc = init_smtc(hwnd, Arc::clone(&cb));
    let _ = ready_tx.send(Some(hwnd.0 as isize));

    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        match msg.message {
            WM_HOTKEY => {
                if hk_enabled.load(Ordering::Acquire) {
                    let ev = match msg.wParam.0 as i32 {
                        HK_PLAY_PAUSE => Some(PlatformMediaEvent::PlayPause),
                        HK_NEXT => Some(PlatformMediaEvent::Next),
                        HK_PREV => Some(PlatformMediaEvent::Previous),
                        HK_STOP => Some(PlatformMediaEvent::Stop),
                        _ => None,
                    };
                    if let Some(ev) = ev {
                        cb(ev);
                    }
                }
            }
            WM_UPDATE_META | WM_SET_HOTKEYS => {
                while let Ok(cmd) = cmd_rx.try_recv() {
                    match cmd {
                        Cmd::Meta(meta) => {
                            if let Some((ref s, _)) = smtc {
                                apply_metadata(s, &meta);
                            }
                        }
                        Cmd::Hotkeys(enabled) => {
                            hk_enabled.store(enabled, Ordering::Release);
                            if enabled {
                                register_media_hotkeys(hwnd);
                            } else {
                                unregister_media_hotkeys(hwnd);
                            }
                        }
                    }
                }
            }
            WM_SHUTDOWN => {
                break;
            }
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }

    unregister_media_hotkeys(hwnd);
    if let Some((s, token)) = smtc {
        let _ = s.RemoveButtonPressed(token);
        let _ = s.SetIsEnabled(false);
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
        CoUninitialize();
    }
}

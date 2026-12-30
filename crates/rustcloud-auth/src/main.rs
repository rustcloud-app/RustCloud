//! Standalone WebView2 sign-in helper for RustCloud.
//! Opens SoundCloud's real sign-in page, waits for the `oauth_token` cookie,
//! prints `TOKEN:<value>` to stdout (piped to `rustcloud-app`), and exits.
//! Never logs or persists the token on disk.

#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy)]
enum UserEvent {
    PollCookies,
}

#[cfg(target_os = "windows")]
fn main() {
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tao::event::{ElementState, Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::keyboard::KeyCode;
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    let window = match WindowBuilder::new()
        .with_title("Вход в SoundCloud")
        .with_inner_size(tao::dpi::LogicalSize::new(980.0, 760.0))
        .with_resizable(false)
        .with_minimizable(false)
        .with_maximizable(false)
        .with_theme(Some(tao::window::Theme::Dark))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(_) => std::process::exit(2),
    };

    let Ok(webview) = WebViewBuilder::new()
        .with_background_color((18, 18, 18, 255))
        .with_url("https://soundcloud.com/signin")
        .build(&window)
    else {
        std::process::exit(3);
    };

    // Poll cookies from a calm background ticker (1 Hz after initial page load) so `MainEventsCleared`
    // is never starved by synchronous WebView2 COM calls during navigation or CAPTCHA challenges.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1600));
        while !stop_bg.load(Ordering::Relaxed) {
            if proxy.send_event(UserEvent::PollCookies).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    });

    let mut polling = false;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                stop.store(true, Ordering::Relaxed);
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::WindowEvent {
                event: WindowEvent::KeyboardInput { event: kev, .. },
                ..
            } if kev.state == ElementState::Pressed
                && matches!(kev.physical_key, KeyCode::Escape) =>
            {
                stop.store(true, Ordering::Relaxed);
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::UserEvent(UserEvent::PollCookies) => {
                if polling || stop.load(Ordering::Relaxed) {
                    return;
                }
                polling = true;
                if let Ok(cookies) = webview.cookies_for_url("https://soundcloud.com")
                    && let Some(tok) = cookies
                        .into_iter()
                        .find(|c| c.name() == "oauth_token")
                        .map(|c| c.value().trim().to_owned())
                        .filter(|v| !v.is_empty())
                {
                    stop.store(true, Ordering::Relaxed);
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "TOKEN:{tok}");
                    let _ = out.flush();
                    *control_flow = ControlFlow::ExitWithCode(0);
                    return;
                }
                polling = false;
            }
            _ => {}
        }
    });
}

#[cfg(not(target_os = "windows"))]
fn main() {
    std::process::exit(1);
}

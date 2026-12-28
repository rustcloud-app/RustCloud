//! Standalone WebView2 sign-in helper for RustCloud.
//! Opens SoundCloud's real sign-in page, waits for the `oauth_token` cookie,
//! prints `TOKEN:<value>` to stdout (piped to `rustcloud-app`), and exits.
//! Never logs or persists the token on disk.

#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
fn main() {
    use std::io::Write;
    use std::time::{Duration, Instant};
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

    let event_loop = EventLoop::new();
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

    let mut next_poll = Instant::now() + Duration::from_millis(700);
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(next_poll);
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) | Event::MainEventsCleared => {
                let now = Instant::now();
                if now < next_poll {
                    return;
                }
                next_poll = now + Duration::from_millis(500);
                if let Ok(cookies) = webview.cookies_for_url("https://soundcloud.com")
                    && let Some(tok) = cookies
                        .into_iter()
                        .find(|c| c.name() == "oauth_token")
                        .map(|c| c.value().trim().to_owned())
                        .filter(|v| !v.is_empty())
                {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "TOKEN:{tok}");
                    let _ = out.flush();
                    *control_flow = ControlFlow::ExitWithCode(0);
                }
            }
            _ => {}
        }
    });
}

#[cfg(not(target_os = "windows"))]
fn main() {
    std::process::exit(1);
}

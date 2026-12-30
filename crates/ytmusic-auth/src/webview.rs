//! System browser launch and optional embedded WebView sign-in flow.

use crate::AuthError;
use crate::cookies::AuthCookies;

/// Entry URL for YouTube Music.
pub const YOUTUBE_MUSIC_URL: &str = "https://music.youtube.com/";

#[cfg(any(target_os = "windows", target_os = "macos", feature = "webview-auth"))]
const GOOGLE_SIGNIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F&hl=en";

/// Returns `true` when the embedded WebView sign-in window is compiled in for this target.
pub fn is_embedded_webview_supported() -> bool {
    cfg!(any(
        target_os = "windows",
        target_os = "macos",
        feature = "webview-auth"
    ))
}

/// Open `https://music.youtube.com/` in the user's default system browser.
pub fn open_system_browser_signin() -> Result<(), AuthError> {
    open::that(YOUTUBE_MUSIC_URL).map_err(|err| {
        AuthError::ExternalTool(format!(
            "failed to open system browser for YouTube Music sign-in: {err}"
        ))
    })
}

/// Open a one-shot embedded WebView window for Google / YouTube Music sign-in, wait until the
/// session reaches `music.youtube.com` with valid authentication cookies, extract them, and close cleanly.
#[cfg(any(target_os = "windows", target_os = "macos", feature = "webview-auth"))]
pub fn run_embedded_signin_webview() -> Result<AuthCookies, AuthError> {
    use std::time::{Duration, Instant};
    use tao::dpi::LogicalSize;
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn;
    use tao::window::WindowBuilder;
    use wry::{PageLoadEvent, WebViewBuilder};

    #[cfg(target_os = "linux")]
    use tao::platform::unix::WindowExtUnix;
    #[cfg(target_os = "linux")]
    use wry::WebViewBuilderExtUnix;

    #[derive(Debug, Clone)]
    enum SignInEvent {
        PageLoaded(String),
        CheckCookies,
    }

    let mut loop_builder = EventLoopBuilder::<SignInEvent>::with_user_event();
    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        loop_builder.with_any_thread(true);
    }
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::EventLoopBuilderExtUnix;
        loop_builder.with_any_thread(true);
    }

    let mut event_loop = loop_builder.build();
    let load_proxy = event_loop.create_proxy();
    let nav_proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Sign in to YouTube Music")
        .with_inner_size(LogicalSize::new(960.0, 720.0))
        .build(&event_loop)
        .map_err(|err| AuthError::WebView(format!("failed to create sign-in window: {err}")))?;

    let builder = WebViewBuilder::new()
        .with_incognito(true)
        .with_url(GOOGLE_SIGNIN_URL)
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = load_proxy.send_event(SignInEvent::PageLoaded(url));
            }
        })
        .with_navigation_handler(move |url| {
            if is_youtube_music_url(&url) {
                let _ = nav_proxy.send_event(SignInEvent::CheckCookies);
            }
            true
        });

    #[cfg(not(target_os = "linux"))]
    let webview = builder
        .build(&window)
        .map_err(|err| AuthError::WebView(format!("failed to initialize embedded webview: {err}")))?;

    #[cfg(target_os = "linux")]
    let webview = {
        let vbox = window.default_vbox().ok_or_else(|| {
            AuthError::WebView("missing default GTK container for sign-in window".into())
        })?;
        builder
            .build_gtk(vbox)
            .map_err(|err| AuthError::WebView(format!("failed to initialize embedded webview: {err}")))?
    };

    let mut on_music_youtube = false;
    let mut outcome: Option<Result<AuthCookies, AuthError>> = None;

    event_loop.run_return(|event, _, control_flow| {
        if on_music_youtube {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500));
        } else {
            *control_flow = ControlFlow::Wait;
        }

        match event {
            Event::UserEvent(SignInEvent::PageLoaded(url)) => {
                on_music_youtube = is_youtube_music_url(&url);
                if on_music_youtube
                    && let Some(cookies) = try_extract_webview_cookies(&webview)
                {
                    outcome = Some(Ok(cookies));
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(SignInEvent::CheckCookies) => {
                on_music_youtube = true;
                if let Some(cookies) = try_extract_webview_cookies(&webview) {
                    outcome = Some(Ok(cookies));
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) if on_music_youtube => {
                if let Some(cookies) = try_extract_webview_cookies(&webview) {
                    outcome = Some(Ok(cookies));
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if outcome.is_none() {
                    outcome = Some(if on_music_youtube {
                        try_extract_webview_cookies(&webview).ok_or(AuthError::Cancelled)
                    } else {
                        Err(AuthError::Cancelled)
                    });
                }
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });

    drop(webview);
    drop(window);

    outcome.unwrap_or(Err(AuthError::Cancelled))
}

/// Fallback when the embedded WebView feature is not enabled (default Linux builds).
#[cfg(not(any(target_os = "windows", target_os = "macos", feature = "webview-auth")))]
pub fn run_embedded_signin_webview() -> Result<AuthCookies, AuthError> {
    Err(AuthError::Unsupported(
        "embedded WebView sign-in is disabled on this build; enable the `webview-auth` feature, import cookies from a local browser, or paste cookies manually".into(),
    ))
}

#[cfg(any(target_os = "windows", target_os = "macos", feature = "webview-auth"))]
fn try_extract_webview_cookies(webview: &wry::WebView) -> Option<AuthCookies> {
    let mut collected: Vec<(Option<String>, String, String)> = Vec::new();

    if let Ok(all) = webview.cookies() {
        for cookie in all {
            collected.push((
                cookie.domain().map(ToOwned::to_owned),
                cookie.name().to_owned(),
                cookie.value().to_owned(),
            ));
        }
    }

    if let Ok(music_cookies) = webview.cookies_for_url(YOUTUBE_MUSIC_URL) {
        for cookie in music_cookies {
            collected.push((
                Some(cookie.domain().unwrap_or("music.youtube.com").to_owned()),
                cookie.name().to_owned(),
                cookie.value().to_owned(),
            ));
        }
    }

    AuthCookies::from_domain_cookies(
        collected
            .iter()
            .map(|(host, name, value)| (host.as_deref(), name.as_str(), value.as_str())),
    )
    .ok()
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    feature = "webview-auth",
    test
))]
fn is_youtube_music_url(raw_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    parsed.scheme() == "https" && parsed.host_str() == Some("music.youtube.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_youtube_music_origin() {
        assert!(is_youtube_music_url("https://music.youtube.com/"));
        assert!(is_youtube_music_url("https://music.youtube.com/library"));
        assert!(!is_youtube_music_url("http://music.youtube.com/"));
        assert!(!is_youtube_music_url(
            "https://accounts.google.com/ServiceLogin"
        ));
        assert!(!is_youtube_music_url("not-a-url"));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", feature = "webview-auth")))]
    #[test]
    fn default_linux_reports_unsupported_embedded_webview() {
        assert!(!is_embedded_webview_supported());
        let err = run_embedded_signin_webview().expect_err("should be unsupported");
        assert!(matches!(err, AuthError::Unsupported(_)));
    }
}

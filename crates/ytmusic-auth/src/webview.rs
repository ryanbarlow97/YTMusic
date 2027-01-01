//! Cross-platform interactive Google / YouTube Music sign-in flows.
//!
//! Prefers launching an installed Chromium-family browser in standalone `--app` window mode with an
//! isolated temporary profile and extracting authenticated cookies over localhost Chrome DevTools
//! Protocol (RFC 6455 WebSocket in pure Rust). Falls back to the built-in OS WebView (`wry`) on
//! Windows/macOS (or Linux builds with the optional `webview-auth` feature) when no Chromium-family
//! browser binary is installed.

use crate::AuthError;
use crate::cookies::AuthCookies;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand::RngExt;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use url::{Host, Url};

/// Entry URL for YouTube Music.
pub const YOUTUBE_MUSIC_URL: &str = "https://music.youtube.com/";

/// Google Sign-In URL that redirects into YouTube Music upon completion.
pub const GOOGLE_SIGNIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F&hl=en";

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const WS_FIN_BIT: u8 = 0x80;
const WS_MASK_BIT: u8 = 0x80;
const WS_OPCODE_CONTINUATION: u8 = 0x0;
const WS_OPCODE_TEXT: u8 = 0x1;
const WS_OPCODE_BINARY: u8 = 0x2;
const WS_OPCODE_CLOSE: u8 = 0x8;
const WS_OPCODE_PING: u8 = 0x9;
const WS_OPCODE_PONG: u8 = 0xA;
const MAX_WS_PAYLOAD_LEN: usize = 16 * 1024 * 1024;
const MAX_WS_HANDSHAKE_HEADER_BYTES: usize = 16 * 1024;
const MAX_WS_HANDSHAKE_HEADERS: usize = 128;

const CDP_IO_TIMEOUT: Duration = Duration::from_secs(5);
const CDP_CALL_TIMEOUT: Duration = Duration::from_secs(5);
const CDP_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const CDP_STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(200);
const SIGNIN_POLL_INTERVAL: Duration = Duration::from_millis(400);
const SIGNIN_MAX_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const BROWSER_GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(800);

const REQUIRED_SESSION_COOKIES: [&str; 4] =
    ["SID", "__Secure-3PSID", "__Secure-1PSID", "LOGIN_INFO"];

static SIGNIN_TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Locate an installed Chromium-family browser binary capable of running in standalone `--app` mode.
///
/// Honors `YTMUSIC_SIGNIN_BROWSER` first when set to an existing executable file.
pub fn find_chromium_app_binary() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("YTMUSIC_SIGNIN_BROWSER")
        && !env_path.is_empty()
    {
        let candidate = PathBuf::from(&env_path);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }

    find_platform_chromium_binary()
}

/// Returns `true` when interactive Google / YouTube Music sign-in is available on this machine
/// (via an installed Chromium-family browser in `--app` mode or an embedded OS WebView).
pub fn is_interactive_signin_supported() -> bool {
    find_chromium_app_binary().is_some()
        || cfg!(any(
            target_os = "windows",
            target_os = "macos",
            feature = "webview-auth"
        ))
}

/// Returns `true` when interactive sign-in window support is available on this target.
pub fn is_embedded_webview_supported() -> bool {
    is_interactive_signin_supported()
}

/// Open `https://music.youtube.com/` in the user's default system browser.
pub fn open_system_browser_signin() -> Result<(), AuthError> {
    open::that(YOUTUBE_MUSIC_URL).map_err(|err| {
        AuthError::ExternalTool(format!(
            "failed to open system browser for YouTube Music sign-in: {err}"
        ))
    })
}

/// Launch the best available interactive Google / YouTube Music sign-in window.
///
/// Prefers a standalone Chromium-family `--app` window with isolated temporary profile and
/// localhost CDP cookie extraction; falls back to the embedded OS WebView on Windows/macOS (or
/// when built with `--features webview-auth`).
pub async fn run_interactive_signin(cancel: Arc<AtomicBool>) -> Result<AuthCookies, AuthError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AuthError::Cancelled);
    }

    if find_chromium_app_binary().is_some() {
        return run_browser_app_signin(cancel).await;
    }

    if cfg!(any(
        target_os = "windows",
        target_os = "macos",
        feature = "webview-auth"
    )) {
        return match tokio::task::spawn_blocking(run_embedded_signin_webview).await {
            Ok(result) => result,
            Err(err) => Err(AuthError::WebView(format!(
                "embedded sign-in task failed unexpectedly: {err}"
            ))),
        };
    }

    Err(AuthError::Unsupported(
        "No supported browser found for Google sign-in window. Use browser import or manual sign-in below."
            .into(),
    ))
}

/// A page in a window of its own, without anything else of the browser. It has a temporary profile.
pub(crate) struct AppWindow {
    pub(crate) cdp: CdpClient,
    http: reqwest::Client,
    targets_url: String,
    // Goes before the profile that it uses
    pub(crate) child: ChildKillGuard,
    temp_dir: TempSignInDir,
}

impl AppWindow {
    pub(crate) async fn open(
        address: &str,
        size: &str,
        class: &str,
        cancel: &AtomicBool,
    ) -> Result<Self, AuthError> {
        let binary = find_chromium_app_binary().ok_or_else(|| {
            AuthError::Unsupported("No supported Chromium-family browser found.".into())
        })?;

        let port = allocate_loopback_port()?;
        let temp_dir = TempSignInDir::new()?;

        let mut cmd = tokio::process::Command::new(&binary);
        let mut user_data_arg = OsString::from("--user-data-dir=");
        user_data_arg.push(temp_dir.path().as_os_str());

        cmd.arg(format!("--app={address}"))
            .arg(user_data_arg)
            .arg(format!("--remote-debugging-port={port}"))
            .arg(format!("--window-size={size}"))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-extensions")
            .arg("--disable-default-apps")
            .arg("--disable-sync")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        if cfg!(target_os = "linux") {
            cmd.arg("--password-store=basic")
                .arg(format!("--class={class}"));
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                cmd.arg("--ozone-platform-hint=auto");
            }
        }

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd.spawn().map_err(|err| {
            AuthError::WebView(format!(
                "failed to launch browser sign-in window `{}`: {err}",
                binary.display()
            ))
        })?;
        // Declared after `temp_dir` so `child_guard` always kills and reaps the child before
        // `temp_dir` removes the temporary profile on any exit path.
        let mut child_guard = ChildKillGuard::new(child);

        tracing::info!(
            binary = %binary.display(),
            port,
            "launched standalone browser sign-in window"
        );

        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|err| {
                AuthError::WebView(format!("failed to build localhost CDP HTTP client: {err}"))
            })?;

        let version_url = format!("http://127.0.0.1:{port}/json/version");
        let targets_url = format!("http://127.0.0.1:{port}/json/list");

        let ws_url =
            wait_for_cdp_websocket_url(&http, &version_url, cancel, &mut child_guard).await?;
        let cdp = CdpClient::connect(&ws_url).await?;

        Ok(Self {
            cdp,
            http,
            targets_url,
            child: child_guard,
            temp_dir,
        })
    }

    /// The pages that are open, or nothing if the browser has gone.
    pub(crate) async fn pages(&self) -> Option<Vec<CdpTargetInfo>> {
        let targets = self.http.get(&self.targets_url).send().await.ok()?;
        let mut targets: Vec<CdpTargetInfo> = targets.json().await.ok()?;
        targets.retain(|target| target.target_type == "page");
        Some(targets)
    }

    pub(crate) async fn close(mut self) {
        drop(self.cdp);
        self.child.wait_or_kill(BROWSER_GRACEFUL_EXIT_TIMEOUT).await;
        drop(self.child);
        drop(self.temp_dir);
    }
}

/// Launch an installed Chromium-family browser in standalone `--app` mode with an ephemeral
/// profile, wait for Google Sign-In to redirect to `https://music.youtube.com/`, extract the
/// authenticated session cookies via localhost CDP WebSocket, and clean up the process and profile.
pub async fn run_browser_app_signin(cancel: Arc<AtomicBool>) -> Result<AuthCookies, AuthError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AuthError::Cancelled);
    }

    let window = AppWindow::open(GOOGLE_SIGNIN_URL, "500,680", "ytmusic-signin", &cancel).await?;
    // The profile comes first here, to go last
    let AppWindow {
        temp_dir,
        child: mut child_guard,
        mut cdp,
        http,
        targets_url,
    } = window;

    let deadline = Instant::now() + SIGNIN_MAX_TIMEOUT;
    let mut saw_page_target = false;
    let mut consecutive_empty_pages: u8 = 0;

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            close_browser_best_effort(&mut cdp).await;
            drop(cdp);
            child_guard.kill_and_reap().await;
            return Err(AuthError::Cancelled);
        }

        if child_guard.has_exited() {
            return Err(AuthError::Cancelled);
        }

        let resp = match http.get(&targets_url).send().await {
            Ok(resp) => resp,
            Err(_) => {
                // Local CDP server closed (user closed the sign-in popup window).
                drop(cdp);
                child_guard
                    .wait_or_kill(BROWSER_GRACEFUL_EXIT_TIMEOUT)
                    .await;
                return Err(AuthError::Cancelled);
            }
        };

        let targets: Vec<CdpTargetInfo> = match resp.json().await {
            Ok(targets) => targets,
            Err(_) => {
                if child_guard.has_exited() || cancel.load(Ordering::Relaxed) {
                    drop(cdp);
                    child_guard.kill_and_reap().await;
                    return Err(AuthError::Cancelled);
                }
                tokio::time::sleep(SIGNIN_POLL_INTERVAL).await;
                continue;
            }
        };

        let mut page_count = 0usize;
        let mut on_music_youtube = false;
        let mut music_page_ws_url: Option<String> = None;
        for target in &targets {
            if target.target_type == "page" {
                page_count += 1;
                if is_youtube_music_url(&target.url) {
                    on_music_youtube = true;
                    if music_page_ws_url.is_none() {
                        music_page_ws_url = target.web_socket_debugger_url.clone();
                    }
                }
            }
        }

        if page_count > 0 {
            saw_page_target = true;
            consecutive_empty_pages = 0;
        } else if saw_page_target {
            consecutive_empty_pages = consecutive_empty_pages.saturating_add(1);
            // On macOS, closing the last browser window can leave the app process alive with zero pages.
            if consecutive_empty_pages >= 3 {
                close_browser_best_effort(&mut cdp).await;
                drop(cdp);
                child_guard
                    .wait_or_kill(BROWSER_GRACEFUL_EXIT_TIMEOUT)
                    .await;
                return Err(AuthError::Cancelled);
            }
        }

        if on_music_youtube {
            match fetch_cdp_cookies(&mut cdp, music_page_ws_url.as_deref()).await {
                Ok(cookies) => {
                    if let Some(auth_cookies) = extract_ready_cdp_cookies(&cookies) {
                        tracing::info!(
                            "captured YouTube Music session cookies from browser sign-in window"
                        );
                        close_browser_best_effort(&mut cdp).await;
                        drop(cdp);
                        child_guard
                            .wait_or_kill(BROWSER_GRACEFUL_EXIT_TIMEOUT)
                            .await;
                        drop(child_guard);
                        drop(temp_dir);
                        return Ok(auth_cookies);
                    }
                }
                Err(err) => {
                    tracing::debug!(
                        error = %err,
                        "failed to query CDP cookies during sign-in poll"
                    );
                }
            }
        }

        tokio::time::sleep(SIGNIN_POLL_INTERVAL).await;
    }

    close_browser_best_effort(&mut cdp).await;
    drop(cdp);
    child_guard
        .wait_or_kill(BROWSER_GRACEFUL_EXIT_TIMEOUT)
        .await;

    Err(AuthError::WebView(
        "Google sign-in timed out after 10 minutes".into(),
    ))
}

/// Open a one-shot embedded WebView window for Google / YouTube Music sign-in, wait until the
/// session reaches `music.youtube.com` with valid authentication cookies, extract them, and close cleanly.
#[cfg(any(target_os = "windows", target_os = "macos", feature = "webview-auth"))]
pub fn run_embedded_signin_webview() -> Result<AuthCookies, AuthError> {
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
    let webview = builder.build(&window).map_err(|err| {
        AuthError::WebView(format!("failed to initialize embedded webview: {err}"))
    })?;

    #[cfg(target_os = "linux")]
    let webview = {
        let vbox = window.default_vbox().ok_or_else(|| {
            AuthError::WebView("missing default GTK container for sign-in window".into())
        })?;
        builder.build_gtk(vbox).map_err(|err| {
            AuthError::WebView(format!("failed to initialize embedded webview: {err}"))
        })?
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
                if on_music_youtube && let Some(cookies) = try_extract_webview_cookies(&webview) {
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

pub(crate) fn is_youtube_music_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    parsed.scheme() == "https" && parsed.host_str() == Some("music.youtube.com")
}

// ---------------------------------------------------------------------------
// Cross-platform Chromium binary discovery
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn find_platform_chromium_binary() -> Option<PathBuf> {
    const LINUX_BROWSER_BINARIES: &[&str] = &[
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "brave-browser-stable",
        "brave-browser",
        "brave",
        "microsoft-edge-stable",
        "microsoft-edge",
        "vivaldi-stable",
        "vivaldi",
        "opera",
        "thorium-browser",
        "com.google.Chrome",
        "org.chromium.Chromium",
        "com.brave.Browser",
        "com.microsoft.Edge",
    ];

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() && !search_dirs.contains(&dir) {
                search_dirs.push(dir);
            }
        }
    }

    for static_dir in [
        "/usr/bin",
        "/usr/local/bin",
        "/snap/bin",
        "/var/lib/flatpak/exports/bin",
    ] {
        let dir = PathBuf::from(static_dir);
        if !search_dirs.contains(&dir) {
            search_dirs.push(dir);
        }
    }

    if let Some(home) = directories::BaseDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    {
        let user_flatpak = home.join(".local/share/flatpak/exports/bin");
        if !search_dirs.contains(&user_flatpak) {
            search_dirs.push(user_flatpak);
        }
    }

    for binary in LINUX_BROWSER_BINARIES {
        for dir in &search_dirs {
            let candidate = dir.join(binary);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

#[cfg(target_os = "windows")]
fn find_platform_chromium_binary() -> Option<PathBuf> {
    const WINDOWS_BROWSER_PATHS: &[&str] = &[
        r"Google\Chrome\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
        r"Vivaldi\Application\vivaldi.exe",
        r"Chromium\Application\chrome.exe",
    ];

    let roots: Vec<PathBuf> = ["LOCALAPPDATA", "PROGRAMFILES", "PROGRAMFILES(X86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
        .collect();

    for rel in WINDOWS_BROWSER_PATHS {
        for root in &roots {
            let candidate = root.join(rel);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

#[cfg(target_os = "macos")]
fn find_platform_chromium_binary() -> Option<PathBuf> {
    const MACOS_BROWSER_PATHS: &[&str] = &[
        "Google Chrome.app/Contents/MacOS/Google Chrome",
        "Brave Browser.app/Contents/MacOS/Brave Browser",
        "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "Chromium.app/Contents/MacOS/Chromium",
        "Vivaldi.app/Contents/MacOS/Vivaldi",
    ];

    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = directories::BaseDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    {
        roots.push(home.join("Applications"));
    }

    for rel in MACOS_BROWSER_PATHS {
        for root in &roots {
            let candidate = root.join(rel);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn find_platform_chromium_binary() -> Option<PathBuf> {
    None
}

// ---------------------------------------------------------------------------
// Isolated temp profile & child process lifecycle guards
// ---------------------------------------------------------------------------

fn allocate_loopback_port() -> Result<u16, AuthError> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|err| {
        AuthError::WebView(format!("failed to allocate local debugging port: {err}"))
    })?;
    let port = listener
        .local_addr()
        .map_err(|err| {
            AuthError::WebView(format!("failed to inspect local debugging port: {err}"))
        })?
        .port();
    drop(listener);
    Ok(port)
}

/// Private RAII temporary directory used for the ephemeral browser sign-in profile.
struct TempSignInDir {
    path: PathBuf,
}

impl TempSignInDir {
    fn new() -> Result<Self, AuthError> {
        let base = std::env::temp_dir();
        let pid = std::process::id();

        for _ in 0..32 {
            let seq = SIGNIN_TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let candidate = base.join(format!("ytmusic-signin-{pid}-{nanos}-{seq}"));
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    let guard = Self { path: candidate };
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(
                            &guard.path,
                            std::fs::Permissions::from_mode(0o700),
                        )?;
                    }
                    return Ok(guard);
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(AuthError::Io(err)),
            }
        }

        Err(AuthError::Io(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "failed to allocate unique temporary sign-in profile directory",
        )))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSignInDir {
    fn drop(&mut self) {
        for attempt in 0..5 {
            match std::fs::remove_dir_all(&self.path) {
                Ok(()) => return,
                Err(err) if err.kind() == ErrorKind::NotFound => return,
                Err(_) if attempt < 4 => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(err) => {
                    tracing::debug!(
                        path = %self.path.display(),
                        error = %err,
                        "failed to remove temporary sign-in profile directory"
                    );
                    return;
                }
            }
        }
    }
}

/// Ensures the spawned Chromium sign-in process is always terminated and reaped before the
/// temporary profile directory is deleted.
pub(crate) struct ChildKillGuard {
    child: Option<tokio::process::Child>,
}

impl ChildKillGuard {
    fn new(child: tokio::process::Child) -> Self {
        Self { child: Some(child) }
    }

    pub(crate) fn has_exited(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return true;
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                self.child = None;
                true
            }
            Ok(None) | Err(_) => false,
        }
    }

    pub(crate) async fn wait_or_kill(&mut self, grace: Duration) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if tokio::time::timeout(grace, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
    }

    async fn kill_and_reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
        }
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            for _ in 0..20 {
                if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Localhost CDP HTTP discovery & cookie extraction
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CdpVersionResponse {
    #[serde(rename = "webSocketDebuggerUrl")]
    web_socket_debugger_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CdpTargetInfo {
    #[serde(rename = "type", default)]
    target_type: String,
    #[serde(default)]
    pub(crate) url: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    pub(crate) web_socket_debugger_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CdpCookie {
    #[serde(default)]
    domain: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
}

async fn wait_for_cdp_websocket_url(
    http: &reqwest::Client,
    version_url: &str,
    cancel: &AtomicBool,
    child_guard: &mut ChildKillGuard,
) -> Result<String, AuthError> {
    let deadline = Instant::now() + CDP_STARTUP_TIMEOUT;

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            child_guard.kill_and_reap().await;
            return Err(AuthError::Cancelled);
        }
        if child_guard.has_exited() {
            return Err(AuthError::Cancelled);
        }

        if let Ok(resp) = http.get(version_url).send().await
            && resp.status().is_success()
            && let Ok(info) = resp.json::<CdpVersionResponse>().await
            && let Some(ws_url) = info.web_socket_debugger_url
            && !ws_url.is_empty()
        {
            return Ok(ws_url);
        }

        tokio::time::sleep(CDP_STARTUP_POLL_INTERVAL).await;
    }

    child_guard.kill_and_reap().await;
    Err(AuthError::WebView(
        "timed out waiting for browser sign-in window remote debugging interface".into(),
    ))
}

pub(crate) async fn close_browser_best_effort(cdp: &mut CdpClient) {
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        cdp.call("Browser.close", serde_json::json!({})),
    )
    .await;
}

pub(crate) async fn fetch_cdp_cookies(
    cdp: &mut CdpClient,
    page_ws_url: Option<&str>,
) -> Result<Vec<CdpCookie>, AuthError> {
    if let Ok(result) = cdp.call("Storage.getCookies", serde_json::json!({})).await
        && let Ok(cookies) = parse_cdp_cookies_value(result)
        && !cookies.is_empty()
    {
        return Ok(cookies);
    }

    match cdp
        .call("Network.getAllCookies", serde_json::json!({}))
        .await
    {
        Ok(result) => parse_cdp_cookies_value(result),
        Err(err) => {
            if let Some(page_url) = page_ws_url {
                let mut page_cdp = CdpClient::connect(page_url).await?;
                if let Ok(result) = page_cdp
                    .call("Storage.getCookies", serde_json::json!({}))
                    .await
                    && let Ok(cookies) = parse_cdp_cookies_value(result)
                    && !cookies.is_empty()
                {
                    return Ok(cookies);
                }
                let result = page_cdp
                    .call("Network.getAllCookies", serde_json::json!({}))
                    .await?;
                return parse_cdp_cookies_value(result);
            }
            Err(err)
        }
    }
}

fn parse_cdp_cookies_value(result: serde_json::Value) -> Result<Vec<CdpCookie>, AuthError> {
    let cookies_val = result
        .get("cookies")
        .cloned()
        .ok_or_else(|| AuthError::WebView("CDP cookie response missing `cookies` array".into()))?;
    serde_json::from_value(cookies_val)
        .map_err(|err| AuthError::WebView(format!("failed to parse CDP cookies payload: {err}")))
}

pub(crate) fn extract_ready_cdp_cookies(cookies: &[CdpCookie]) -> Option<AuthCookies> {
    let has_session_cookie = cookies.iter().any(|cookie| {
        let name = cookie.name.trim();
        let value = cookie.value.trim();
        !value.is_empty()
            && crate::cookies::domain_priority(&cookie.domain).is_some()
            && REQUIRED_SESSION_COOKIES.contains(&name)
    });

    if !has_session_cookie {
        return None;
    }

    AuthCookies::from_domain_cookies(cookies.iter().map(|cookie| {
        (
            Some(cookie.domain.as_str()),
            cookie.name.as_str(),
            cookie.value.as_str(),
        )
    }))
    .ok()
}

// ---------------------------------------------------------------------------
// Pure-Rust RFC 6455 localhost CDP WebSocket client
// ---------------------------------------------------------------------------

pub(crate) struct CdpClient {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    next_id: u64,
}

impl CdpClient {
    pub(crate) async fn connect(ws_url: &str) -> Result<Self, AuthError> {
        let parsed = Url::parse(ws_url).map_err(|err| {
            AuthError::WebView(format!("invalid CDP WebSocket URL `{ws_url}`: {err}"))
        })?;
        if parsed.scheme() != "ws" {
            return Err(AuthError::WebView(format!(
                "unsupported CDP WebSocket scheme `{}` (expected `ws`)",
                parsed.scheme()
            )));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| AuthError::WebView("CDP WebSocket URL is missing host".into()))?;
        let port = parsed.port().unwrap_or(80);
        let host_header = format!("{host}:{port}");

        let mut target = parsed.path().to_owned();
        if target.is_empty() {
            target.push('/');
        }
        if let Some(query) = parsed.query() {
            target.push('?');
            target.push_str(query);
        }

        let stream = tokio::time::timeout(CDP_IO_TIMEOUT, connect_ws_tcp(&parsed, port))
            .await
            .map_err(|_| {
                AuthError::WebView("timed out connecting to browser debugging socket".into())
            })?
            .map_err(|err| {
                AuthError::WebView(format!(
                    "failed to connect to browser debugging socket: {err}"
                ))
            })?;
        let _ = stream.set_nodelay(true);

        let (read_half, mut writer) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        let key_bytes: [u8; 16] = random_bytes();
        let ws_key = STANDARD.encode(key_bytes);
        let expected_accept = compute_ws_accept_key(&ws_key);

        // Intentionally omit `Origin` so Chromium 111+ accepts localhost CDP upgrades without
        // requiring `--remote-allow-origins=*`.
        let request = format!(
            "GET {target} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\
             \r\n"
        );

        tokio::time::timeout(CDP_IO_TIMEOUT, async {
            writer.write_all(request.as_bytes()).await.map_err(|err| {
                AuthError::WebView(format!("failed to send CDP WebSocket handshake: {err}"))
            })?;
            writer.flush().await.map_err(|err| {
                AuthError::WebView(format!("failed to flush CDP WebSocket handshake: {err}"))
            })?;

            verify_ws_handshake_response(&mut reader, &expected_accept).await
        })
        .await
        .map_err(|_| {
            AuthError::WebView("timed out waiting for CDP WebSocket handshake".into())
        })??;

        Ok(Self {
            reader,
            writer,
            next_id: 1,
        })
    }

    pub(crate) async fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, AuthError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);

        let request = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let payload = serde_json::to_string(&request).map_err(|err| {
            AuthError::WebView(format!("failed to serialize CDP request `{method}`: {err}"))
        })?;

        tokio::time::timeout(CDP_CALL_TIMEOUT, async {
            send_client_ws_frame(&mut self.writer, WS_OPCODE_TEXT, payload.as_bytes()).await?;

            loop {
                let Some(text) = read_ws_text_message(&mut self.reader, &mut self.writer).await?
                else {
                    return Err(AuthError::WebView(format!(
                        "CDP WebSocket closed before `{method}` response arrived"
                    )));
                };

                let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };

                if value.get("id").and_then(serde_json::Value::as_u64) != Some(id) {
                    continue;
                }

                if let Some(err_obj) = value.get("error") {
                    let message = err_obj
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown CDP error");
                    return Err(AuthError::WebView(format!(
                        "CDP `{method}` returned error: {message}"
                    )));
                }

                return Ok(value
                    .get("result")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({})));
            }
        })
        .await
        .map_err(|_| AuthError::WebView(format!("CDP `{method}` timed out")))?
    }
}

async fn connect_ws_tcp(parsed: &Url, port: u16) -> std::io::Result<TcpStream> {
    match parsed.host() {
        Some(Host::Ipv4(ip)) => TcpStream::connect(SocketAddr::from((ip, port))).await,
        Some(Host::Ipv6(ip)) => TcpStream::connect(SocketAddr::from((ip, port))).await,
        Some(Host::Domain(domain)) => TcpStream::connect((domain, port)).await,
        None => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "missing WebSocket host",
        )),
    }
}

fn compute_ws_accept_key(client_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(client_key.as_bytes());
    hasher.update(WS_GUID.as_bytes());
    let digest = hasher.finalize();
    STANDARD.encode(digest)
}

async fn verify_ws_handshake_response<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    expected_accept: &str,
) -> Result<(), AuthError> {
    let mut status_line = String::new();
    let n = reader.read_line(&mut status_line).await.map_err(|err| {
        AuthError::WebView(format!(
            "failed to read CDP WebSocket handshake status: {err}"
        ))
    })?;
    if n == 0 {
        return Err(AuthError::WebView(
            "browser closed connection during CDP WebSocket handshake".into(),
        ));
    }

    let status_trimmed = status_line.trim_end_matches(['\r', '\n']);
    let mut parts = status_trimmed.split_whitespace();
    let http_version = parts.next().unwrap_or("");
    let status_code = parts.next().unwrap_or("");
    if !http_version.starts_with("HTTP/1.") || status_code != "101" {
        return Err(AuthError::WebView(format!(
            "unexpected CDP WebSocket handshake status: `{status_trimmed}`"
        )));
    }

    let mut has_upgrade_websocket = false;
    let mut has_connection_upgrade = false;
    let mut accept_header: Option<String> = None;
    let mut saw_header_end = false;
    let mut total_bytes = n;

    for _ in 0..MAX_WS_HANDSHAKE_HEADERS {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await.map_err(|err| {
            AuthError::WebView(format!(
                "failed to read CDP WebSocket handshake header: {err}"
            ))
        })?;
        if read == 0 {
            return Err(AuthError::WebView(
                "unexpected EOF during CDP WebSocket handshake headers".into(),
            ));
        }
        total_bytes = total_bytes.saturating_add(read);
        if total_bytes > MAX_WS_HANDSHAKE_HEADER_BYTES {
            return Err(AuthError::WebView(
                "CDP WebSocket handshake headers exceeded size limit".into(),
            ));
        }

        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            saw_header_end = true;
            break;
        }

        if let Some((name, value)) = trimmed.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
                has_upgrade_websocket = true;
            } else if name.eq_ignore_ascii_case("connection")
                && value
                    .split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
            {
                has_connection_upgrade = true;
            } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
                accept_header = Some(value.to_owned());
            }
        }
    }

    if !saw_header_end {
        return Err(AuthError::WebView(
            "CDP WebSocket handshake had too many headers".into(),
        ));
    }

    if !has_upgrade_websocket || !has_connection_upgrade {
        return Err(AuthError::WebView(
            "CDP WebSocket handshake missing required Upgrade/Connection headers".into(),
        ));
    }

    match accept_header.as_deref() {
        Some(actual) if actual == expected_accept => Ok(()),
        Some(actual) => Err(AuthError::WebView(format!(
            "CDP WebSocket Sec-WebSocket-Accept mismatch (expected `{expected_accept}`, got `{actual}`)"
        ))),
        None => Err(AuthError::WebView(
            "CDP WebSocket handshake missing Sec-WebSocket-Accept header".into(),
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WsFrame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

fn encode_ws_frame(fin: bool, opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
    let len = payload.len();
    let ext_len = if len <= 125 {
        0
    } else if len <= usize::from(u16::MAX) {
        2
    } else {
        8
    };
    let mask_len = if mask.is_some() { 4 } else { 0 };

    let mut out = Vec::with_capacity(2 + ext_len + mask_len + len);
    let first_byte = (if fin { WS_FIN_BIT } else { 0 }) | (opcode & 0x0F);
    out.push(first_byte);

    let mask_flag = if mask.is_some() { WS_MASK_BIT } else { 0 };
    if len <= 125 {
        out.push(mask_flag | (len as u8));
    } else if len <= usize::from(u16::MAX) {
        out.push(mask_flag | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(mask_flag | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }

    if let Some(mask_key) = mask {
        out.extend_from_slice(&mask_key);
        for (i, &byte) in payload.iter().enumerate() {
            out.push(byte ^ mask_key[i & 3]);
        }
    } else {
        out.extend_from_slice(payload);
    }

    out
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    rand::rng().fill(&mut buf);
    buf
}

async fn send_client_ws_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    opcode: u8,
    payload: &[u8],
) -> Result<(), AuthError> {
    let mask: [u8; 4] = random_bytes();
    let frame = encode_ws_frame(true, opcode, payload, Some(mask));
    writer
        .write_all(&frame)
        .await
        .map_err(|err| AuthError::WebView(format!("failed to write CDP WebSocket frame: {err}")))?;
    writer
        .flush()
        .await
        .map_err(|err| AuthError::WebView(format!("failed to flush CDP WebSocket frame: {err}")))?;
    Ok(())
}

async fn read_ws_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<WsFrame, AuthError> {
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await.map_err(|err| {
        AuthError::WebView(format!("failed to read WebSocket frame header: {err}"))
    })?;

    let fin = (header[0] & WS_FIN_BIT) != 0;
    if (header[0] & 0x70) != 0 {
        return Err(AuthError::WebView(
            "received WebSocket frame with unsupported RSV bits".into(),
        ));
    }
    let opcode = header[0] & 0x0F;
    let masked = (header[1] & WS_MASK_BIT) != 0;
    let len_code = header[1] & 0x7F;

    let payload_len: usize = match len_code {
        0..=125 => usize::from(len_code),
        126 => {
            let mut ext = [0u8; 2];
            reader.read_exact(&mut ext).await.map_err(|err| {
                AuthError::WebView(format!(
                    "failed to read 16-bit WebSocket payload length: {err}"
                ))
            })?;
            usize::from(u16::from_be_bytes(ext))
        }
        127 => {
            let mut ext = [0u8; 8];
            reader.read_exact(&mut ext).await.map_err(|err| {
                AuthError::WebView(format!(
                    "failed to read 64-bit WebSocket payload length: {err}"
                ))
            })?;
            let raw_len = u64::from_be_bytes(ext);
            if (raw_len & (1u64 << 63)) != 0 || raw_len > MAX_WS_PAYLOAD_LEN as u64 {
                return Err(AuthError::WebView(format!(
                    "WebSocket payload length {raw_len} exceeds supported limit"
                )));
            }
            usize::try_from(raw_len).map_err(|_| {
                AuthError::WebView("WebSocket payload length exceeds platform address space".into())
            })?
        }
        _ => unreachable!("7-bit length code is always in 0..=127"),
    };

    if payload_len > MAX_WS_PAYLOAD_LEN {
        return Err(AuthError::WebView(format!(
            "WebSocket payload length {payload_len} exceeds supported limit"
        )));
    }

    if opcode >= 0x8 && (!fin || payload_len > 125) {
        return Err(AuthError::WebView(
            "received invalid fragmented or oversized WebSocket control frame".into(),
        ));
    }

    let mask_key = if masked {
        let mut key = [0u8; 4];
        reader.read_exact(&mut key).await.map_err(|err| {
            AuthError::WebView(format!("failed to read WebSocket masking key: {err}"))
        })?;
        Some(key)
    } else {
        None
    };

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload).await.map_err(|err| {
            AuthError::WebView(format!("failed to read WebSocket frame payload: {err}"))
        })?;
    }

    if let Some(key) = mask_key {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= key[i & 3];
        }
    }

    Ok(WsFrame {
        fin,
        opcode,
        payload,
    })
}

async fn read_ws_text_message<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
) -> Result<Option<String>, AuthError> {
    let mut message_buf: Vec<u8> = Vec::new();
    let mut in_fragmented_text = false;

    loop {
        let frame = read_ws_frame(reader).await?;
        match frame.opcode {
            WS_OPCODE_PING => {
                send_client_ws_frame(writer, WS_OPCODE_PONG, &frame.payload).await?;
            }
            WS_OPCODE_PONG => {}
            WS_OPCODE_CLOSE => {
                let close_payload = if frame.payload.len() >= 2 {
                    &frame.payload[..2]
                } else {
                    &[]
                };
                let _ = send_client_ws_frame(writer, WS_OPCODE_CLOSE, close_payload).await;
                return Ok(None);
            }
            WS_OPCODE_TEXT => {
                if in_fragmented_text {
                    return Err(AuthError::WebView(
                        "received WebSocket text frame before prior fragmented message finished"
                            .into(),
                    ));
                }
                if frame.fin {
                    let text = String::from_utf8(frame.payload).map_err(|err| {
                        AuthError::WebView(format!("invalid UTF-8 in WebSocket text frame: {err}"))
                    })?;
                    return Ok(Some(text));
                }
                message_buf.clear();
                message_buf.extend_from_slice(&frame.payload);
                in_fragmented_text = true;
            }
            WS_OPCODE_CONTINUATION => {
                if !in_fragmented_text {
                    return Err(AuthError::WebView(
                        "received unexpected WebSocket continuation frame".into(),
                    ));
                }
                if message_buf.len().saturating_add(frame.payload.len()) > MAX_WS_PAYLOAD_LEN {
                    return Err(AuthError::WebView(
                        "reassembled WebSocket message exceeded size limit".into(),
                    ));
                }
                message_buf.extend_from_slice(&frame.payload);
                if frame.fin {
                    let text = String::from_utf8(message_buf).map_err(|err| {
                        AuthError::WebView(format!(
                            "invalid UTF-8 in reassembled WebSocket message: {err}"
                        ))
                    })?;
                    return Ok(Some(text));
                }
            }
            WS_OPCODE_BINARY => {
                if !frame.fin {
                    loop {
                        let cont = read_ws_frame(reader).await?;
                        match cont.opcode {
                            WS_OPCODE_PING => {
                                send_client_ws_frame(writer, WS_OPCODE_PONG, &cont.payload).await?;
                            }
                            WS_OPCODE_PONG => {}
                            WS_OPCODE_CLOSE => return Ok(None),
                            WS_OPCODE_CONTINUATION if cont.fin => break,
                            WS_OPCODE_CONTINUATION => {}
                            other => {
                                return Err(AuthError::WebView(format!(
                                    "unexpected WebSocket opcode {other:#x} during binary continuation"
                                )));
                            }
                        }
                    }
                }
            }
            other => {
                return Err(AuthError::WebView(format!(
                    "unsupported WebSocket frame opcode: {other:#x}"
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn cdp_cookie(domain: &str, name: &str, value: &str) -> CdpCookie {
        CdpCookie {
            domain: domain.to_owned(),
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn recognizes_youtube_music_origin() {
        assert!(is_youtube_music_url("https://music.youtube.com/"));
        assert!(is_youtube_music_url("https://music.youtube.com/library"));
        assert!(!is_youtube_music_url("http://music.youtube.com/"));
        assert!(!is_youtube_music_url(
            "https://accounts.google.com/ServiceLogin"
        ));
        assert!(!is_youtube_music_url("https://accounts.google.com/"));
        assert!(!is_youtube_music_url("https://consent.youtube.com/"));
        assert!(!is_youtube_music_url("not-a-url"));
    }

    #[test]
    fn rfc6455_ws_accept_key_matches_standard_vector() {
        assert_eq!(
            compute_ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[tokio::test]
    async fn ws_frame_encode_decode_roundtrip_sizes_and_masking() {
        let payloads: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"hello, CDP!".to_vec(),
            vec![b'a'; 125],
            vec![b'b'; 126],
            vec![b'c'; 300],
            vec![b'd'; 70_000],
        ];
        let mask = Some([0x37, 0xFA, 0x21, 0x3D]);

        for payload in payloads {
            for mask_opt in [None, mask] {
                let wire = encode_ws_frame(true, WS_OPCODE_TEXT, &payload, mask_opt);

                // Check length encoding header byte matches RFC 6455 thresholds.
                let len_code = wire[1] & 0x7F;
                if payload.len() <= 125 {
                    assert_eq!(usize::from(len_code), payload.len());
                } else if payload.len() <= usize::from(u16::MAX) {
                    assert_eq!(len_code, 126);
                } else {
                    assert_eq!(len_code, 127);
                }
                assert_eq!((wire[1] & WS_MASK_BIT) != 0, mask_opt.is_some());

                let mut cursor = Cursor::new(wire);
                let decoded = read_ws_frame(&mut cursor)
                    .await
                    .expect("frame should decode cleanly");
                assert!(decoded.fin);
                assert_eq!(decoded.opcode, WS_OPCODE_TEXT);
                assert_eq!(decoded.payload, payload);
                assert_eq!(cursor.position() as usize, cursor.get_ref().len());
            }
        }
    }

    #[tokio::test]
    async fn ws_text_message_reassembles_continuations_and_replies_to_ping() {
        let mut incoming = Vec::new();
        incoming.extend_from_slice(&encode_ws_frame(false, WS_OPCODE_TEXT, b"{\"id\":1,", None));
        incoming.extend_from_slice(&encode_ws_frame(true, WS_OPCODE_PING, b"keepalive", None));
        incoming.extend_from_slice(&encode_ws_frame(
            true,
            WS_OPCODE_CONTINUATION,
            b"\"result\":{}}",
            None,
        ));
        incoming.extend_from_slice(&encode_ws_frame(
            true,
            WS_OPCODE_CLOSE,
            &1000u16.to_be_bytes(),
            None,
        ));

        let mut reader = Cursor::new(incoming);
        let mut writer: Vec<u8> = Vec::new();

        let msg = read_ws_text_message(&mut reader, &mut writer)
            .await
            .expect("fragmented message should succeed");
        assert_eq!(msg.as_deref(), Some("{\"id\":1,\"result\":{}}"));

        let closed = read_ws_text_message(&mut reader, &mut writer)
            .await
            .expect("close frame should return Ok(None)");
        assert_eq!(closed, None);

        // Verify Pong reply followed by Close echo were written as masked client frames.
        let mut reply_cursor = Cursor::new(writer);
        let pong = read_ws_frame(&mut reply_cursor)
            .await
            .expect("should write pong reply");
        assert!(pong.fin);
        assert_eq!(pong.opcode, WS_OPCODE_PONG);
        assert_eq!(pong.payload, b"keepalive");

        let close_echo = read_ws_frame(&mut reply_cursor)
            .await
            .expect("should write close echo");
        assert!(close_echo.fin);
        assert_eq!(close_echo.opcode, WS_OPCODE_CLOSE);
        assert_eq!(close_echo.payload, 1000u16.to_be_bytes());
    }

    #[test]
    fn extract_ready_cdp_cookies_requires_session_cookie_and_respects_precedence() {
        // Partial pre-auth cookies without SID / __Secure-3PSID / __Secure-1PSID / LOGIN_INFO must be rejected.
        let partial = vec![
            cdp_cookie(".youtube.com", "SAPISID", "partial_sapisid"),
            cdp_cookie(".youtube.com", "YSC", "ysc_val"),
        ];
        assert_eq!(extract_ready_cdp_cookies(&partial), None);

        // Session cookie on an unrelated domain must not satisfy authentication readiness.
        let unrelated_session = vec![
            cdp_cookie(".youtube.com", "SAPISID", "yt_sapisid"),
            cdp_cookie(".example.com", "SID", "other_site_sid"),
        ];
        assert_eq!(extract_ready_cdp_cookies(&unrelated_session), None);

        // Empty session cookie value must be rejected.
        let empty_session = vec![
            cdp_cookie(".youtube.com", "SAPISID", "yt_sapisid"),
            cdp_cookie(".youtube.com", "LOGIN_INFO", "   "),
        ];
        assert_eq!(extract_ready_cdp_cookies(&empty_session), None);

        // Full authenticated cookies with .music.youtube.com > .youtube.com > .google.com precedence.
        let full = vec![
            cdp_cookie(".example.com", "SAPISID", "ignored_example"),
            cdp_cookie(".google.com", "SAPISID", "google_sapisid"),
            cdp_cookie(".youtube.com", "SAPISID", "youtube_sapisid"),
            cdp_cookie(".music.youtube.com", "SAPISID", "music_sapisid"),
            cdp_cookie(".google.com", "HSID", "google_hsid"),
            cdp_cookie(".youtube.com", "HSID", "youtube_hsid"),
            cdp_cookie(".youtube.com", "__Secure-3PSID", "secure_3psid_val"),
        ];
        let parsed = extract_ready_cdp_cookies(&full).expect("full cookies should be accepted");
        assert_eq!(parsed.sapisid, "music_sapisid");
        assert!(parsed.raw_header.contains("SAPISID=music_sapisid"));
        assert!(parsed.raw_header.contains("HSID=youtube_hsid"));
        assert!(
            parsed
                .raw_header
                .contains("__Secure-3PSID=secure_3psid_val")
        );
        assert!(!parsed.raw_header.contains("ignored_example"));

        // Verify .youtube.com takes precedence over .google.com when .music.youtube.com is absent,
        // and LOGIN_INFO satisfies the authenticated session check.
        let yt_over_google = vec![
            cdp_cookie(".google.com", "SAPISID", "google_sapisid"),
            cdp_cookie(".youtube.com", "SAPISID", "youtube_sapisid"),
            cdp_cookie(".youtube.com", "LOGIN_INFO", "login_info_token"),
        ];
        let parsed_yt = extract_ready_cdp_cookies(&yt_over_google)
            .expect("youtube + LOGIN_INFO cookies should be accepted");
        assert_eq!(parsed_yt.sapisid, "youtube_sapisid");
        assert!(parsed_yt.raw_header.contains("LOGIN_INFO=login_info_token"));
    }

    #[test]
    fn temp_signin_dir_creates_and_removes_directory_on_drop() {
        let dir = TempSignInDir::new().expect("create temp sign-in dir");
        let path = dir.path().to_path_buf();
        assert!(path.is_dir(), "temp sign-in directory should exist");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("read temp dir metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "temp sign-in directory should be 0700 on Unix");
        }

        std::fs::write(path.join("dummy-cookie-store"), b"ephemeral")
            .expect("write file inside temp sign-in dir");
        drop(dir);
        assert!(
            !path.exists(),
            "temp sign-in directory must be removed on drop"
        );
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", feature = "webview-auth")))]
    #[test]
    fn default_linux_reports_unsupported_embedded_webview() {
        assert_eq!(
            is_embedded_webview_supported(),
            is_interactive_signin_supported()
        );
        let err = run_embedded_signin_webview().expect_err("should be unsupported");
        assert!(matches!(err, AuthError::Unsupported(_)));
    }
}

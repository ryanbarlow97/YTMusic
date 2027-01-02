//! Cross-platform Google Sign-In & browser cookie session management.

pub mod browsers;
pub mod cookies;
pub mod site;
pub mod webview;

pub use browsers::*;
pub use cookies::*;
pub use site::{SiteSession, run_site_window};
pub use webview::{
    GOOGLE_SIGNIN_URL, YOUTUBE_MUSIC_URL, find_chromium_app_binary, is_embedded_webview_supported,
    is_interactive_signin_supported, open_system_browser_signin, run_browser_app_signin,
    run_embedded_signin_webview, run_interactive_signin,
};

/// The programs this one starts get no console of their own.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Errors returned by authentication, cookie parsing, browser import, and webview sign-in flows.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(
        "missing required YouTube Music authentication cookie (expected SAPISID, __Secure-3PAPISID, or __Secure-1PAPISID); sign in to music.youtube.com and try again"
    )]
    MissingAuthCookie,

    #[error("invalid cookie input: {0}")]
    InvalidCookieInput(String),

    #[error("keyring error: {0}")]
    Keyring(String),

    #[error("browser profile not found: {0}")]
    BrowserNotFound(String),

    #[error("sqlite cookie database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("external tool error: {0}")]
    ExternalTool(String),

    #[error("embedded sign-in failed: {0}")]
    WebView(String),

    #[error("sign-in was cancelled")]
    Cancelled,

    #[error("unsupported operation: {0}")]
    Unsupported(String),

    #[error("core error: {0}")]
    Core(#[from] ytmusic_core::CoreError),
}

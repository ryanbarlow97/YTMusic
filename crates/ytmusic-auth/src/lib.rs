//! Cross-platform Google Sign-In & browser cookie session management.

pub mod browsers;
pub mod cookies;
pub mod webview;

pub use browsers::*;
pub use cookies::*;
pub use webview::*;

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

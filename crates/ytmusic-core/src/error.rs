use thiserror::Error;

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("config error: {0}")]
    Config(String),
    #[error("auth required: {0}")]
    AuthRequired(String),
    #[error("api error ({status}): {message}")]
    Api { status: u16, message: String },
    #[error(
        "YouTube Music has nothing to show here. It may be gone, or not available to this account."
    )]
    NoPage,
    #[error("parse error: {0}")]
    Parse(String),
    #[error("stream unavailable: {0}")]
    Stream(String),
    #[error("offline mode is enabled")]
    Offline,
    #[error("{0}")]
    Other(String),
}

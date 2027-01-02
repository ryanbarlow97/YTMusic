//! Clean-room Last.fm Web Services 2.0 authentication, Now Playing, and scrobbling client.
//!
//! Credentials are supplied either through user settings (`IntegrationsSettings`) or optional
//! compile-time environment variables (`YTMUSIC_LASTFM_API_KEY` / `YTMUSIC_LASTFM_API_SECRET`).
//! Authenticated session keys are stored in the platform keyring via [`ytmusic_core::SecretStore`].

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use chrono::Utc;
use md5::{Digest, Md5};
use reqwest::StatusCode;
use serde_json::Value;
use url::{Url, form_urlencoded};
use ytmusic_core::{
    IntegrationsSettings, PlaybackState, PlayerSnapshot, RepeatMode, SecretStore, Track, VideoType,
};

/// Last.fm Web Services 2.0 endpoint.
pub const LASTFM_API_URL: &str = "https://ws.audioscrobbler.com/2.0/";
/// Last.fm browser authorization endpoint.
pub const LASTFM_AUTH_URL: &str = "https://www.last.fm/api/auth/";
/// Keyring entry identifier used with [`SecretStore`].
pub const LASTFM_SESSION_SECRET_KEY: &str = "lastfm_session_key";
/// Minimum track length (in seconds) eligible for scrobbling per Last.fm rules.
pub const MIN_SCROBBLE_DURATION_SECS: u32 = 30;
/// Maximum actual playback time (in seconds) required before scrobbling (4 minutes).
pub const MAX_SCROBBLE_THRESHOLD_SECS: f64 = 240.0;
/// Maximum number of failed scrobbles retained in memory for retry (also Last.fm's batch limit).
pub const MAX_PENDING_SCROBBLES: usize = 50;

const RETRY_COOLDOWN: Duration = Duration::from_secs(30);
const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const REPEAT_RESTART_NEAR_START_SECS: f64 = 5.0;
const REPEAT_RESTART_MIN_REWIND_SECS: f64 = 10.0;

// ---------------------------------------------------------------------------
// Credentials & Session Persistence
// ---------------------------------------------------------------------------

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Resolves the active Last.fm `(api_key, api_secret)` pair.
///
/// User-configured values in [`IntegrationsSettings`] take priority over optional compile-time
/// credentials (`YTMUSIC_LASTFM_API_KEY` and `YTMUSIC_LASTFM_API_SECRET`). Partial user
/// configuration returns `None` so mismatched keys and secrets are never paired together.
pub fn resolve_credentials(settings: &IntegrationsSettings) -> Option<(String, String)> {
    let user_key = non_empty_trimmed(settings.lastfm_api_key.as_deref());
    let user_secret = non_empty_trimmed(settings.lastfm_api_secret.as_deref());

    match (user_key, user_secret) {
        (Some(key), Some(secret)) => Some((key, secret)),
        (Some(_), None) | (None, Some(_)) => None,
        (None, None) => {
            let env_key = non_empty_trimmed(option_env!("YTMUSIC_LASTFM_API_KEY"));
            let env_secret = non_empty_trimmed(option_env!("YTMUSIC_LASTFM_API_SECRET"));
            match (env_key, env_secret) {
                (Some(key), Some(secret)) => Some((key, secret)),
                _ => None,
            }
        }
    }
}

/// Returns `true` when a complete Last.fm `(api_key, api_secret)` pair is available.
pub fn has_credentials(settings: &IntegrationsSettings) -> bool {
    resolve_credentials(settings).is_some()
}

/// Loads the persisted Last.fm session key from the platform keyring, if present.
pub fn load_session_key() -> Option<String> {
    SecretStore::get(LASTFM_SESSION_SECRET_KEY)
        .as_deref()
        .and_then(|s| non_empty_trimmed(Some(s)))
}

/// Returns `true` if a persisted Last.fm session key exists in [`SecretStore`].
pub fn is_connected() -> bool {
    load_session_key().is_some()
}

/// Removes the persisted Last.fm session key from [`SecretStore`].
pub fn disconnect() {
    if let Err(err) = SecretStore::delete(LASTFM_SESSION_SECRET_KEY) {
        tracing::warn!(%err, "failed to delete Last.fm session key from keyring");
    }
}

// ---------------------------------------------------------------------------
// API Signing & Authentication Flow
// ---------------------------------------------------------------------------

/// Computes the Last.fm API 2.0 MD5 request signature (`api_sig`).
///
/// Excludes `format`, `callback`, and `api_sig`, sorts remaining parameters alphabetically by key,
/// concatenates `key + value` verbatim, appends `api_secret`, and returns the lowercase hex MD5
/// digest.
pub fn sign_params(params: &[(&str, &str)], api_secret: &str) -> String {
    let mut filtered: Vec<(&str, &str)> = params
        .iter()
        .copied()
        .filter(|(key, _)| !matches!(*key, "format" | "callback" | "api_sig"))
        .collect();
    filtered.sort_by(|a, b| a.0.cmp(b.0));

    let mut hasher = Md5::new();
    for (key, value) in filtered {
        hasher.update(key.as_bytes());
        hasher.update(value.as_bytes());
    }
    hasher.update(api_secret.as_bytes());

    hex::encode(hasher.finalize())
}

/// Requests an unauthorized Last.fm authentication token and builds the browser approval URL.
///
/// Returns `(token, authorize_url)` where `authorize_url` points to
/// `https://www.last.fm/api/auth/?api_key=...&token=...`.
pub async fn get_auth_token(
    client: &reqwest::Client,
    api_key: &str,
    api_secret: &str,
) -> Result<(String, String), String> {
    get_auth_token_with_base(client, LASTFM_API_URL, api_key, api_secret).await
}

async fn get_auth_token_with_base(
    client: &reqwest::Client,
    api_base_url: &str,
    api_key: &str,
    api_secret: &str,
) -> Result<(String, String), String> {
    let api_key = api_key.trim();
    let api_secret = api_secret.trim();
    if api_key.is_empty() || api_secret.is_empty() {
        return Err("Last.fm API key and secret are required".to_owned());
    }

    let signed_params = [("api_key", api_key), ("method", "auth.getToken")];
    let api_sig = sign_params(&signed_params, api_secret);
    let url = Url::parse_with_params(
        api_base_url,
        &[
            ("method", "auth.getToken"),
            ("api_key", api_key),
            ("api_sig", api_sig.as_str()),
            ("format", "json"),
        ],
    )
    .map_err(|err| format!("failed to build Last.fm auth.getToken URL: {err}"))?;

    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| format!("Last.fm auth.getToken request failed: {err}"))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| format!("failed to read Last.fm auth.getToken response: {err}"))?;

    let payload = parse_lastfm_response(status, &body).map_err(|err| err.into_message())?;
    let token = payload
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Last.fm auth.getToken response missing token".to_owned())?
        .to_owned();

    let authorize_url = Url::parse_with_params(
        LASTFM_AUTH_URL,
        &[("api_key", api_key), ("token", token.as_str())],
    )
    .map_err(|err| format!("failed to build Last.fm authorize URL: {err}"))?
    .to_string();

    Ok((token, authorize_url))
}

/// Exchanges a user-approved Last.fm token for a persistent session key and username, saving
/// `session_key` into [`SecretStore`] under [`LASTFM_SESSION_SECRET_KEY`].
pub async fn exchange_session(
    client: &reqwest::Client,
    api_key: &str,
    api_secret: &str,
    token: &str,
) -> Result<(String, String), String> {
    let (session_key, username) =
        exchange_session_with_base(client, LASTFM_API_URL, api_key, api_secret, token).await?;

    SecretStore::set(LASTFM_SESSION_SECRET_KEY, &session_key)
        .map_err(|err| format!("failed to store Last.fm session key in keyring: {err}"))?;

    Ok((session_key, username))
}

async fn exchange_session_with_base(
    client: &reqwest::Client,
    api_base_url: &str,
    api_key: &str,
    api_secret: &str,
    token: &str,
) -> Result<(String, String), String> {
    let api_key = api_key.trim();
    let api_secret = api_secret.trim();
    let token = token.trim();
    if api_key.is_empty() || api_secret.is_empty() {
        return Err("Last.fm API key and secret are required".to_owned());
    }
    if token.is_empty() {
        return Err("Last.fm authorization token is required".to_owned());
    }

    let signed_params = [
        ("api_key", api_key),
        ("method", "auth.getSession"),
        ("token", token),
    ];
    let api_sig = sign_params(&signed_params, api_secret);
    let url = Url::parse_with_params(
        api_base_url,
        &[
            ("method", "auth.getSession"),
            ("api_key", api_key),
            ("token", token),
            ("api_sig", api_sig.as_str()),
            ("format", "json"),
        ],
    )
    .map_err(|err| format!("failed to build Last.fm auth.getSession URL: {err}"))?;

    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| format!("Last.fm auth.getSession request failed: {err}"))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| format!("failed to read Last.fm auth.getSession response: {err}"))?;

    let payload = parse_lastfm_response(status, &body).map_err(|err| err.into_message())?;
    let session = payload
        .get("session")
        .and_then(Value::as_object)
        .ok_or_else(|| "Last.fm auth.getSession response missing session object".to_owned())?;

    let session_key = session
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Last.fm auth.getSession response missing session key".to_owned())?
        .to_owned();

    let username = session
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Last.fm auth.getSession response missing username".to_owned())?
        .to_owned();

    Ok((session_key, username))
}

// ---------------------------------------------------------------------------
// Metadata Cleaning & Scrobble Eligibility Rules
// ---------------------------------------------------------------------------

/// Strips YouTube's auto-generated `" - Topic"` channel suffix (case-insensitive) and trims
/// surrounding whitespace.
pub fn clean_artist_name(raw: &str) -> String {
    let mut trimmed = raw.trim();
    loop {
        if trimmed.eq_ignore_ascii_case("- topic") || trimmed.eq_ignore_ascii_case("\u{2013} topic")
        {
            return String::new();
        }
        if let Some(stripped) = strip_suffix_ignore_ascii_case(trimmed, " - topic")
            .or_else(|| strip_suffix_ignore_ascii_case(trimmed, " \u{2013} topic"))
        {
            trimmed = stripped.trim_end();
        } else {
            break;
        }
    }
    trimmed.to_owned()
}

fn strip_suffix_ignore_ascii_case<'a>(input: &'a str, suffix: &str) -> Option<&'a str> {
    if input.len() < suffix.len() {
        return None;
    }
    let split_at = input.len() - suffix.len();
    if !input.is_char_boundary(split_at) {
        return None;
    }
    let (head, tail) = input.split_at(split_at);
    if tail.eq_ignore_ascii_case(suffix) {
        Some(head)
    } else {
        None
    }
}

/// Trims surrounding whitespace from a track title.
pub fn clean_track_title(raw: &str) -> String {
    raw.trim().to_owned()
}

/// Extracts a cleaned artist string by joining non-empty [`Track::artists`] links, falling back
/// to [`Track::author`].
pub fn extract_artist(track: &Track) -> Option<String> {
    let joined: Vec<String> = track
        .artists
        .iter()
        .map(|link| clean_artist_name(&link.text))
        .filter(|name| !name.is_empty())
        .collect();

    if !joined.is_empty() {
        return Some(joined.join(", "));
    }

    let fallback = clean_artist_name(&track.author);
    if fallback.is_empty() {
        None
    } else {
        Some(fallback)
    }
}

/// Resolves the track's effective duration in seconds, preferring [`Track::duration_seconds`] and
/// falling back to [`PlayerSnapshot::duration_secs`] when metadata duration is `0`.
pub fn effective_duration_secs(track: &Track, snapshot_duration_secs: f64) -> f64 {
    if track.duration_seconds > 0 {
        f64::from(track.duration_seconds)
    } else if snapshot_duration_secs.is_finite() && snapshot_duration_secs > 0.0 {
        snapshot_duration_secs
    } else {
        0.0
    }
}

/// How long the track is without what is left out of it.
fn music_secs(track: &Track, snapshot: &PlayerSnapshot) -> f64 {
    if snapshot.left_out.is_empty() {
        effective_duration_secs(track, snapshot.duration_secs)
    } else {
        snapshot.music_before(snapshot.duration_secs)
    }
}

/// Computes the minimum actual playback time (in seconds) required before scrobbling:
/// so many percent of the track, and never more than 240.
pub fn scrobble_threshold_secs(duration_secs: f64, percent: u8) -> f64 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return MAX_SCROBBLE_THRESHOLD_SECS;
    }
    let share = f64::from(percent.clamp(50, 100)) / 100.0;
    (duration_secs * share).min(MAX_SCROBBLE_THRESHOLD_SECS)
}

/// Returns `true` when `track` obeys all Last.fm scrobbling invariants:
/// - Not a podcast episode ([`VideoType::PodcastEpisode`])
/// - Not a live stream (`is_live == false`)
/// - Effective duration is at least 30 seconds
/// - Both cleaned title and cleaned artist are non-empty
pub fn is_track_scrobbleable(track: &Track, snapshot_duration_secs: f64) -> bool {
    if track.video_type == VideoType::PodcastEpisode || track.is_live {
        return false;
    }
    let duration = effective_duration_secs(track, snapshot_duration_secs);
    if duration < f64::from(MIN_SCROBBLE_DURATION_SECS) {
        return false;
    }
    !clean_track_title(&track.title).is_empty() && extract_artist(track).is_some()
}

// ---------------------------------------------------------------------------
// Scrobble Data Types
// ---------------------------------------------------------------------------

/// Cleaned track metadata sent to Last.fm `track.updateNowPlaying` and `track.scrobble`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrobbleTrack {
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    pub duration_secs: u32,
}

impl ScrobbleTrack {
    /// Builds cleaned Last.fm metadata if the track is eligible for scrobbling.
    pub fn from_track(track: &Track, snapshot_duration_secs: f64) -> Option<Self> {
        if !is_track_scrobbleable(track, snapshot_duration_secs) {
            return None;
        }
        let artist = extract_artist(track)?;
        let title = clean_track_title(&track.title);
        if title.is_empty() {
            return None;
        }
        let album = track
            .album
            .as_ref()
            .map(|link| link.text.trim())
            .filter(|text| !text.is_empty())
            .map(ToOwned::to_owned);
        let duration_secs = effective_duration_secs(track, snapshot_duration_secs)
            .round()
            .clamp(0.0, f64::from(u32::MAX)) as u32;

        Some(Self {
            artist,
            track: title,
            album,
            duration_secs,
        })
    }
}

/// A completed scrobble ready for submission or buffered in the retry queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingScrobble {
    pub track: ScrobbleTrack,
    /// UTC Unix timestamp (seconds) when playback of this session began.
    pub timestamp: i64,
}

/// Actions emitted by a single pure transition of [`LastFmScrobbler::process_snapshot_at`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScrobbleActions {
    pub now_playing: Option<ScrobbleTrack>,
    pub scrobble: Option<PendingScrobble>,
}

// ---------------------------------------------------------------------------
// Internal State Machine & API Error Classification
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ActiveTrackState {
    track_id: String,
    queue_index: Option<usize>,
    /// Without what is left out of it.
    duration_secs: f64,
    scrobble_track: Option<ScrobbleTrack>,
    started_at_unix: Option<i64>,
    accumulated_play_secs: f64,
    last_playing_at: Option<Instant>,
    last_position_secs: f64,
    now_playing_sent: bool,
    scrobbled: bool,
}

impl ActiveTrackState {
    fn new(track: &Track, snapshot: &PlayerSnapshot) -> Self {
        let duration_secs = music_secs(track, snapshot);
        let scrobble_track = ScrobbleTrack::from_track(track, snapshot.duration_secs);
        Self {
            track_id: track.id.clone(),
            queue_index: snapshot.current_index,
            duration_secs,
            scrobble_track,
            started_at_unix: None,
            accumulated_play_secs: 0.0,
            last_playing_at: None,
            last_position_secs: sanitize_position(snapshot.position_secs),
            now_playing_sent: false,
            scrobbled: false,
        }
    }

    fn refresh_metadata(&mut self, track: &Track, snapshot: &PlayerSnapshot) {
        let updated_duration = music_secs(track, snapshot);
        if updated_duration > 0.0 {
            self.duration_secs = updated_duration;
        }
        if self.scrobble_track.is_none() {
            self.scrobble_track = ScrobbleTrack::from_track(track, snapshot.duration_secs);
        }
    }

    fn accumulate_playing_elapsed(&mut self, now: Instant) {
        if let Some(prev) = self.last_playing_at {
            let dt = now.saturating_duration_since(prev).as_secs_f64();
            self.accumulated_play_secs += dt;
        }
    }

    fn maybe_emit_scrobble(&mut self, fallback_unix: i64, percent: u8) -> Option<PendingScrobble> {
        if self.scrobbled {
            return None;
        }
        let scrobble_track = self.scrobble_track.as_ref()?;
        if self.duration_secs < f64::from(MIN_SCROBBLE_DURATION_SECS) {
            return None;
        }
        let threshold = scrobble_threshold_secs(self.duration_secs, percent);
        if self.accumulated_play_secs >= threshold {
            self.scrobbled = true;
            Some(PendingScrobble {
                track: scrobble_track.clone(),
                timestamp: self.started_at_unix.unwrap_or(fallback_unix),
            })
        } else {
            None
        }
    }
}

#[derive(Debug)]
enum LastFmApiError {
    Transient(String),
    InvalidSession(String),
    Permanent(String),
}

impl LastFmApiError {
    fn into_message(self) -> String {
        match self {
            Self::Transient(msg) | Self::InvalidSession(msg) | Self::Permanent(msg) => msg,
        }
    }
}

fn sanitize_position(position_secs: f64) -> f64 {
    if position_secs.is_finite() && position_secs >= 0.0 {
        position_secs
    } else {
        0.0
    }
}

fn is_same_track_restart(snapshot: &PlayerSnapshot, session: &ActiveTrackState) -> bool {
    let repeating_same_track = snapshot.repeat == RepeatMode::One
        || (snapshot.repeat == RepeatMode::All && snapshot.queue.len() == 1);
    let queue_slot_changed = matches!(
        (session.queue_index, snapshot.current_index),
        (Some(prev), Some(curr)) if prev != curr
    );

    if !repeating_same_track && !queue_slot_changed {
        return false;
    }

    let curr_pos = snapshot.music_before(sanitize_position(snapshot.position_secs));
    let prev_pos = snapshot.music_before(session.last_position_secs);
    let threshold = scrobble_threshold_secs(session.duration_secs, 50);
    let near_end = (session.duration_secs - 5.0).max(REPEAT_RESTART_MIN_REWIND_SECS);
    let progressed_enough = session.scrobbled || prev_pos >= threshold || prev_pos >= near_end;

    curr_pos <= REPEAT_RESTART_NEAR_START_SECS
        && prev_pos - curr_pos >= REPEAT_RESTART_MIN_REWIND_SECS
        && progressed_enough
}

fn parse_lastfm_response(status: StatusCode, body: &str) -> Result<Value, LastFmApiError> {
    match serde_json::from_str::<Value>(body) {
        Ok(json) => {
            if let Some(code) = json.get("error").and_then(Value::as_i64) {
                let message = json
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown Last.fm API error");
                let detail = format!("Last.fm API error ({code}): {message}");
                return Err(match code {
                    8 | 11 | 16 | 29 => LastFmApiError::Transient(detail),
                    9 => LastFmApiError::InvalidSession(detail),
                    _ => LastFmApiError::Permanent(detail),
                });
            }

            if !status.is_success() {
                let detail = format!("Last.fm HTTP {status}");
                return Err(classify_http_status(status, detail));
            }

            Ok(json)
        }
        Err(err) => {
            let detail = format!("invalid Last.fm JSON response (HTTP {status}): {err}");
            Err(classify_http_status(status, detail))
        }
    }
}

fn classify_http_status(status: StatusCode, detail: String) -> LastFmApiError {
    if status.is_server_error()
        || status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::REQUEST_TIMEOUT
    {
        LastFmApiError::Transient(detail)
    } else {
        LastFmApiError::Permanent(detail)
    }
}

fn encode_form_body(params: &[(&str, &str)]) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in params {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

// ---------------------------------------------------------------------------
// Stateful Scrobbler & Now Playing Client
// ---------------------------------------------------------------------------

/// Stateful Last.fm scrobbler and Now Playing client.
///
/// Tracks actual wall-clock playback duration while [`PlaybackState::Playing`], enforces Last.fm's
/// duration/podcast/deduplication invariants, emits `track.updateNowPlaying` once per track start,
/// and buffers transient `track.scrobble` failures in a bounded in-memory queue (up to 50 items)
/// for automatic batch retry when connectivity returns.
#[derive(Debug)]
pub struct LastFmScrobbler {
    client: reqwest::Client,
    api_base_url: String,
    enabled: bool,
    percent: u8,
    credentials: Option<(String, String)>,
    session_key: Option<String>,
    session_invalid: bool,
    active: Option<ActiveTrackState>,
    pending: VecDeque<PendingScrobble>,
    next_retry_at: Option<Instant>,
    last_error: Option<String>,
}

impl LastFmScrobbler {
    /// Creates a new scrobbler using the supplied `reqwest::Client` and current settings.
    ///
    /// Loads the saved session key from [`SecretStore`] when Last.fm is enabled.
    pub fn new(client: reqwest::Client, settings: &IntegrationsSettings) -> Self {
        let credentials = resolve_credentials(settings);
        let session_key = if settings.lastfm_enabled {
            load_session_key()
        } else {
            None
        };
        Self {
            client,
            api_base_url: LASTFM_API_URL.to_owned(),
            enabled: settings.lastfm_enabled,
            percent: settings.lastfm_percent,
            credentials,
            session_key,
            session_invalid: false,
            active: None,
            pending: VecDeque::new(),
            next_retry_at: None,
            last_error: None,
        }
    }

    /// Convenience constructor building a default HTTP client with a 15-second request timeout.
    pub fn from_settings(settings: &IntegrationsSettings) -> Self {
        let client = reqwest::Client::builder()
            .timeout(DEFAULT_HTTP_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self::new(client, settings)
    }

    #[cfg(test)]
    fn with_api_base_url(
        client: reqwest::Client,
        api_base_url: impl Into<String>,
        settings: &IntegrationsSettings,
        session_key: Option<String>,
    ) -> Self {
        Self {
            client,
            api_base_url: api_base_url.into(),
            enabled: settings.lastfm_enabled,
            percent: settings.lastfm_percent,
            credentials: resolve_credentials(settings),
            session_key: non_empty_trimmed(session_key.as_deref()),
            session_invalid: false,
            active: None,
            pending: VecDeque::new(),
            next_retry_at: None,
            last_error: None,
        }
    }

    /// Applies updated [`IntegrationsSettings`], reloading credentials and session key if needed.
    pub fn configure(&mut self, settings: &IntegrationsSettings) {
        self.enabled = settings.lastfm_enabled;
        self.percent = settings.lastfm_percent;
        self.credentials = resolve_credentials(settings);

        if self.enabled {
            if self.session_key.is_none() {
                self.session_key = load_session_key();
                if self.session_key.is_some() {
                    self.session_invalid = false;
                }
            }
        } else {
            self.active = None;
            self.last_error = None;
        }
    }

    /// Sets or clears the in-memory session key (for example right after [`exchange_session`]).
    /// What was played until then is dropped, since it belongs to the account before.
    pub fn set_session_key(&mut self, session_key: Option<String>) {
        self.session_key = non_empty_trimmed(session_key.as_deref());
        self.active = None;
        self.pending.clear();
        self.session_invalid = false;
        self.last_error = None;
        self.next_retry_at = None;
    }

    /// Reloads the session key from [`SecretStore`].
    pub fn reload_session(&mut self) {
        let key = load_session_key();
        self.set_session_key(key);
    }

    /// Deletes the persisted session key and clears all in-memory session and queue state.
    pub fn clear_session(&mut self) {
        disconnect();
        self.session_key = None;
        self.session_invalid = false;
        self.active = None;
        self.pending.clear();
        self.next_retry_at = None;
        self.last_error = None;
    }

    /// Returns whether Last.fm scrobbling is enabled in settings.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns `true` when Last.fm is enabled, has valid credentials, and has a usable session key.
    pub fn is_ready(&self) -> bool {
        self.enabled
            && self.credentials.is_some()
            && self.session_key.is_some()
            && !self.session_invalid
    }

    /// Returns the most recent Last.fm error message, if unhealthy.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Number of failed scrobbles currently buffered for retry.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Read-only view of buffered pending scrobbles.
    pub fn pending_scrobbles(&self) -> &VecDeque<PendingScrobble> {
        &self.pending
    }

    /// Total actual played seconds accumulated for the active track session.
    pub fn active_played_secs(&self) -> f64 {
        self.active
            .as_ref()
            .map_or(0.0, |session| session.accumulated_play_secs)
    }

    /// Whether the active track session has already been scrobbled.
    pub fn active_scrobbled(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|session| session.scrobbled)
    }

    /// Appends a scrobble to the in-memory retry queue, capping the queue at
    /// [`MAX_PENDING_SCROBBLES`] (50) by discarding the oldest entries when full.
    pub fn enqueue_pending(&mut self, item: PendingScrobble) {
        if self.pending.iter().any(|existing| existing == &item) {
            return;
        }
        while self.pending.len() >= MAX_PENDING_SCROBBLES {
            self.pending.pop_front();
        }
        self.pending.push_back(item);
    }

    /// Advances the internal scrobble state machine deterministically without performing network
    /// I/O, returning any `Now Playing` and `Scrobble` actions triggered by `snapshot`.
    pub fn process_snapshot_at(
        &mut self,
        snapshot: &PlayerSnapshot,
        now: Instant,
        now_unix: i64,
    ) -> ScrobbleActions {
        let mut actions = ScrobbleActions::default();

        // Stopped or no track: finalize any outgoing playing session and reset state.
        let Some(track) = snapshot.track.as_ref() else {
            if let Some(mut outgoing) = self.active.take() {
                outgoing.accumulate_playing_elapsed(now);
                actions.scrobble = outgoing.maybe_emit_scrobble(now_unix, self.percent);
            }
            return actions;
        };

        if snapshot.state == PlaybackState::Stopped {
            if let Some(mut outgoing) = self.active.take() {
                outgoing.accumulate_playing_elapsed(now);
                actions.scrobble = outgoing.maybe_emit_scrobble(now_unix, self.percent);
            }
            return actions;
        }

        // Determine if we changed tracks or restarted the same track on repeat-one.
        let should_reset = match self.active.as_ref() {
            None => true,
            Some(session) => {
                session.track_id != track.id || is_same_track_restart(snapshot, session)
            }
        };

        if should_reset {
            if let Some(mut outgoing) = self.active.take() {
                outgoing.accumulate_playing_elapsed(now);
                actions.scrobble = outgoing.maybe_emit_scrobble(now_unix, self.percent);
            }
            self.active = Some(ActiveTrackState::new(track, snapshot));
        }

        let Some(session) = self.active.as_mut() else {
            return actions;
        };

        session.refresh_metadata(track, snapshot);
        session.queue_index = snapshot.current_index;
        session.last_position_secs = sanitize_position(snapshot.position_secs);

        match snapshot.state {
            PlaybackState::Playing => {
                if session.started_at_unix.is_none() {
                    session.started_at_unix = Some(now_unix);
                }
                session.accumulate_playing_elapsed(now);
                session.last_playing_at = Some(now);

                if !session.now_playing_sent
                    && let Some(meta) = session.scrobble_track.as_ref()
                {
                    session.now_playing_sent = true;
                    actions.now_playing = Some(meta.clone());
                }

                if actions.scrobble.is_none() {
                    actions.scrobble = session.maybe_emit_scrobble(now_unix, self.percent);
                }
            }
            PlaybackState::Paused | PlaybackState::Buffering | PlaybackState::Loading => {
                // Capture played time up to the pause/buffer boundary, then freeze accumulation.
                session.accumulate_playing_elapsed(now);
                session.last_playing_at = None;
                if actions.scrobble.is_none() {
                    actions.scrobble = session.maybe_emit_scrobble(now_unix, self.percent);
                }
            }
            PlaybackState::Stopped => {}
        }

        actions
    }

    /// Processes the latest playback snapshot and executes any resulting Last.fm API calls
    /// (`track.updateNowPlaying`, `track.scrobble`, and periodic retry flushing).
    pub async fn update(&mut self, snapshot: &PlayerSnapshot) {
        if !self.enabled || self.credentials.is_none() || self.session_key.is_none() {
            self.active = None;
            return;
        }

        let now = Instant::now();
        let now_unix = Utc::now().timestamp();
        let actions = self.process_snapshot_at(snapshot, now, now_unix);

        if self.session_invalid {
            if let Some(scrobble) = actions.scrobble {
                self.enqueue_pending(scrobble);
            }
            return;
        }

        if let Some(scrobble) = actions.scrobble {
            if self.pending.is_empty() {
                self.submit_single_scrobble(scrobble).await;
            } else {
                self.enqueue_pending(scrobble);
                let _ = self.flush_pending().await;
            }
        }

        if let Some(now_playing) = actions.now_playing {
            let recovered = self.submit_now_playing(&now_playing).await;
            if recovered && !self.pending.is_empty() {
                let _ = self.flush_pending().await;
            }
        } else if !self.pending.is_empty()
            && self
                .next_retry_at
                .is_none_or(|retry_at| Instant::now() >= retry_at)
        {
            let _ = self.flush_pending().await;
        }
    }

    /// Attempts to submit all buffered pending scrobbles to Last.fm in a single batch request.
    ///
    /// Returns the number of scrobbles submitted on success. Transient failures leave the queue
    /// intact for a future retry.
    pub async fn flush_pending(&mut self) -> Result<usize, String> {
        if self.pending.is_empty() {
            return Ok(0);
        }
        if !self.is_ready() {
            return Err("Last.fm scrobbler is not configured and authenticated".to_owned());
        }

        let Some((api_key, api_secret)) = self.credentials.clone() else {
            return Err("Last.fm API credentials are missing".to_owned());
        };
        let Some(session_key) = self.session_key.clone() else {
            return Err("Last.fm session key is missing".to_owned());
        };

        let batch: Vec<PendingScrobble> = self
            .pending
            .iter()
            .take(MAX_PENDING_SCROBBLES)
            .cloned()
            .collect();
        let count = batch.len();

        match self
            .send_scrobble_batch(&api_key, &api_secret, &session_key, &batch)
            .await
        {
            Ok(()) => {
                self.pending.drain(..count);
                self.last_error = None;
                self.next_retry_at = None;
                tracing::debug!(count, "flushed pending Last.fm scrobbles");
                Ok(count)
            }
            Err(LastFmApiError::Transient(msg)) => {
                tracing::warn!(%msg, queued = self.pending.len(), "Last.fm batch scrobble failed transiently; keeping queue");
                self.last_error = Some(msg.clone());
                self.next_retry_at = Some(Instant::now() + RETRY_COOLDOWN);
                Err(msg)
            }
            Err(LastFmApiError::InvalidSession(msg)) => {
                tracing::warn!(%msg, "Last.fm session key rejected; re-authentication required");
                self.session_invalid = true;
                self.last_error = Some(msg.clone());
                Err(msg)
            }
            Err(LastFmApiError::Permanent(msg)) => {
                tracing::warn!(%msg, count, "Last.fm permanently rejected scrobble batch; dropping batch");
                self.pending.drain(..count);
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    async fn submit_now_playing(&mut self, track: &ScrobbleTrack) -> bool {
        let Some((api_key, api_secret)) = self.credentials.clone() else {
            return false;
        };
        let Some(session_key) = self.session_key.clone() else {
            return false;
        };

        match self
            .send_now_playing(&api_key, &api_secret, &session_key, track)
            .await
        {
            Ok(()) => {
                self.last_error = None;
                true
            }
            Err(LastFmApiError::InvalidSession(msg)) => {
                tracing::warn!(%msg, "Last.fm session key rejected on updateNowPlaying");
                self.session_invalid = true;
                self.last_error = Some(msg);
                false
            }
            Err(err) => {
                let msg = err.into_message();
                tracing::debug!(%msg, artist = %track.artist, track = %track.track, "Last.fm updateNowPlaying failed");
                self.last_error = Some(msg);
                false
            }
        }
    }

    async fn submit_single_scrobble(&mut self, item: PendingScrobble) {
        let Some((api_key, api_secret)) = self.credentials.clone() else {
            return;
        };
        let Some(session_key) = self.session_key.clone() else {
            return;
        };

        match self
            .send_scrobble_batch(
                &api_key,
                &api_secret,
                &session_key,
                std::slice::from_ref(&item),
            )
            .await
        {
            Ok(()) => {
                self.last_error = None;
                self.next_retry_at = None;
                tracing::debug!(
                    artist = %item.track.artist,
                    track = %item.track.track,
                    "scrobbled track to Last.fm"
                );
            }
            Err(LastFmApiError::Transient(msg)) => {
                tracing::warn!(
                    %msg,
                    artist = %item.track.artist,
                    track = %item.track.track,
                    "Last.fm scrobble failed transiently; queued for retry"
                );
                self.enqueue_pending(item);
                self.last_error = Some(msg);
                self.next_retry_at = Some(Instant::now() + RETRY_COOLDOWN);
            }
            Err(LastFmApiError::InvalidSession(msg)) => {
                tracing::warn!(%msg, "Last.fm session key rejected on scrobble; queuing until reconnect");
                self.enqueue_pending(item);
                self.session_invalid = true;
                self.last_error = Some(msg);
            }
            Err(LastFmApiError::Permanent(msg)) => {
                tracing::warn!(
                    %msg,
                    artist = %item.track.artist,
                    track = %item.track.track,
                    "Last.fm permanently rejected scrobble"
                );
                self.last_error = Some(msg);
            }
        }
    }

    async fn send_now_playing(
        &self,
        api_key: &str,
        api_secret: &str,
        session_key: &str,
        track: &ScrobbleTrack,
    ) -> Result<(), LastFmApiError> {
        let duration_string = (track.duration_secs > 0).then(|| track.duration_secs.to_string());

        let mut params: Vec<(&str, &str)> = vec![
            ("method", "track.updateNowPlaying"),
            ("api_key", api_key),
            ("sk", session_key),
            ("artist", track.artist.as_str()),
            ("track", track.track.as_str()),
        ];
        if let Some(album) = track.album.as_deref() {
            params.push(("album", album));
        }
        if let Some(duration) = duration_string.as_deref() {
            params.push(("duration", duration));
        }

        let api_sig = sign_params(&params, api_secret);
        params.push(("api_sig", api_sig.as_str()));
        params.push(("format", "json"));

        self.post_form(&params).await.map(|_| ())
    }

    async fn send_scrobble_batch(
        &self,
        api_key: &str,
        api_secret: &str,
        session_key: &str,
        batch: &[PendingScrobble],
    ) -> Result<(), LastFmApiError> {
        if batch.is_empty() {
            return Ok(());
        }

        let owned_params = build_scrobble_params(api_key, session_key, batch);
        let mut param_refs: Vec<(&str, &str)> = owned_params
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        let api_sig = sign_params(&param_refs, api_secret);
        param_refs.push(("api_sig", api_sig.as_str()));
        param_refs.push(("format", "json"));

        let response = self.post_form(&param_refs).await?;
        if let Some(ignored) = response.pointer("/scrobbles/@attr/ignored").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        }) && ignored > 0
        {
            tracing::debug!(
                ignored,
                batch_len = batch.len(),
                "Last.fm ignored some scrobbles"
            );
        }
        Ok(())
    }

    async fn post_form(&self, params: &[(&str, &str)]) -> Result<Value, LastFmApiError> {
        let body = encode_form_body(params);
        let response = self
            .client
            .post(&self.api_base_url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(|err| LastFmApiError::Transient(format!("Last.fm request failed: {err}")))?;

        let status = response.status();
        let text = response.text().await.map_err(|err| {
            LastFmApiError::Transient(format!("failed to read Last.fm response body: {err}"))
        })?;

        parse_lastfm_response(status, &text)
    }
}

fn build_scrobble_params(
    api_key: &str,
    session_key: &str,
    batch: &[PendingScrobble],
) -> Vec<(String, String)> {
    let mut params = vec![
        ("method".to_owned(), "track.scrobble".to_owned()),
        ("api_key".to_owned(), api_key.to_owned()),
        ("sk".to_owned(), session_key.to_owned()),
    ];

    if batch.len() == 1 {
        let item = &batch[0];
        params.push(("artist".to_owned(), item.track.artist.clone()));
        params.push(("track".to_owned(), item.track.track.clone()));
        params.push(("timestamp".to_owned(), item.timestamp.to_string()));
        if let Some(album) = &item.track.album {
            params.push(("album".to_owned(), album.clone()));
        }
        if item.track.duration_secs > 0 {
            params.push(("duration".to_owned(), item.track.duration_secs.to_string()));
        }
    } else {
        for (idx, item) in batch.iter().enumerate() {
            params.push((format!("artist[{idx}]"), item.track.artist.clone()));
            params.push((format!("track[{idx}]"), item.track.track.clone()));
            params.push((format!("timestamp[{idx}]"), item.timestamp.to_string()));
            if let Some(album) = &item.track.album {
                params.push((format!("album[{idx}]"), album.clone()));
            }
            if item.track.duration_secs > 0 {
                params.push((
                    format!("duration[{idx}]"),
                    item.track.duration_secs.to_string(),
                ));
            }
        }
    }

    params
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;
    use ytmusic_core::{LikeStatus, Link};

    fn sample_track(id: &str, duration_seconds: u32, video_type: VideoType) -> Track {
        Track {
            id: id.to_owned(),
            title: "Around the World".to_owned(),
            author: "Daft Punk - Topic".to_owned(),
            artists: vec![Link {
                text: "Daft Punk - Topic".to_owned(),
                browse: None,
            }],
            album: Some(Link {
                text: "Homework".to_owned(),
                browse: None,
            }),
            channel_id: None,
            duration_seconds,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Indifferent,
            video_type,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    fn snapshot_for(
        track: Option<Track>,
        state: PlaybackState,
        position_secs: f64,
        repeat: RepeatMode,
    ) -> PlayerSnapshot {
        let duration_secs = track
            .as_ref()
            .map_or(0.0, |t| f64::from(t.duration_seconds));
        PlayerSnapshot {
            track,
            state,
            position_secs,
            duration_secs,
            repeat,
            ..PlayerSnapshot::default()
        }
    }

    fn enabled_settings() -> IntegrationsSettings {
        IntegrationsSettings {
            lastfm_enabled: true,
            lastfm_api_key: Some("test_api_key".to_owned()),
            lastfm_api_secret: Some("test_api_secret".to_owned()),
            ..IntegrationsSettings::default()
        }
    }

    #[test]
    fn sign_params_matches_known_md5_vectors_and_excludes_format_and_callback() {
        // Known vector: md5("api_keymykeymethodauth.getTokenmysecret")
        let sig = sign_params(
            &[
                ("method", "auth.getToken"),
                ("api_key", "mykey"),
                ("format", "json"),
                ("callback", "https://example.invalid/cb"),
            ],
            "mysecret",
        );
        assert_eq!(sig, "a406fb2d3374c330c41e8f648498ecf0");

        // Unsorted multi-field vector with format & callback omitted:
        // md5("api_keytestkeyartistDaft Punkmethodtrack.scrobbletrackAround the Worldtestsecret")
        let sig2 = sign_params(
            &[
                ("track", "Around the World"),
                ("format", "json"),
                ("method", "track.scrobble"),
                ("callback", "cb"),
                ("artist", "Daft Punk"),
                ("api_key", "testkey"),
            ],
            "testsecret",
        );
        assert_eq!(sig2, "bbdbd3fa4173c4fb5b9bfb77a6aa5ee5");

        // UTF-8 vector:
        // md5("api_key12345artistBjörkmethodtrack.updateNowPlayingtrackJógasecret")
        let sig3 = sign_params(
            &[
                ("method", "track.updateNowPlaying"),
                ("track", "Jóga"),
                ("artist", "Björk"),
                ("api_key", "12345"),
            ],
            "secret",
        );
        assert_eq!(sig3, "3edb593378d4dcca59db4f4c58e2d96e");
    }

    #[test]
    fn has_credentials_validates_complete_non_empty_pairs() {
        let mut settings = IntegrationsSettings::default();
        if option_env!("YTMUSIC_LASTFM_API_KEY").is_none()
            || option_env!("YTMUSIC_LASTFM_API_SECRET").is_none()
        {
            assert!(!has_credentials(&settings));
        }

        // Partial configuration is rejected even if build-time credentials existed.
        settings.lastfm_api_key = Some("only-key".to_owned());
        assert!(!has_credentials(&settings));

        settings.lastfm_api_secret = Some("   ".to_owned());
        assert!(!has_credentials(&settings));

        settings.lastfm_api_secret = Some("valid-secret".to_owned());
        assert!(has_credentials(&settings));
        assert_eq!(
            resolve_credentials(&settings),
            Some(("only-key".to_owned(), "valid-secret".to_owned()))
        );
    }

    #[test]
    fn rejects_tracks_shorter_than_30_seconds() {
        let short_29 = sample_track("short-29", 29, VideoType::MusicAudio);
        let short_0 = sample_track("short-0", 0, VideoType::MusicAudio);
        let exact_30 = sample_track("exact-30", 30, VideoType::MusicAudio);

        assert!(!is_track_scrobbleable(&short_29, 29.0));
        assert!(!is_track_scrobbleable(&short_0, 0.0));
        assert!(is_track_scrobbleable(&exact_30, 30.0));

        let mut scrobbler = LastFmScrobbler::with_api_base_url(
            reqwest::Client::new(),
            LASTFM_API_URL,
            &enabled_settings(),
            Some("sk".to_owned()),
        );
        let t0 = Instant::now();
        let snap0 = snapshot_for(
            Some(short_29.clone()),
            PlaybackState::Playing,
            0.0,
            RepeatMode::None,
        );
        let actions0 = scrobbler.process_snapshot_at(&snap0, t0, 1_700_000_000);
        assert!(actions0.now_playing.is_none());
        assert!(actions0.scrobble.is_none());

        let snap1 = snapshot_for(
            Some(short_29),
            PlaybackState::Playing,
            28.0,
            RepeatMode::None,
        );
        let actions1 =
            scrobbler.process_snapshot_at(&snap1, t0 + Duration::from_secs(28), 1_700_000_028);
        assert!(actions1.now_playing.is_none());
        assert!(actions1.scrobble.is_none());
    }

    #[test]
    fn rejects_podcast_episodes_even_when_long() {
        let podcast = sample_track("pod-1", 3600, VideoType::PodcastEpisode);
        assert!(!is_track_scrobbleable(&podcast, 3600.0));

        let mut scrobbler = LastFmScrobbler::with_api_base_url(
            reqwest::Client::new(),
            LASTFM_API_URL,
            &enabled_settings(),
            Some("sk".to_owned()),
        );
        let t0 = Instant::now();
        let start = snapshot_for(
            Some(podcast.clone()),
            PlaybackState::Playing,
            0.0,
            RepeatMode::None,
        );
        let a0 = scrobbler.process_snapshot_at(&start, t0, 1_700_000_000);
        assert!(a0.now_playing.is_none());
        assert!(a0.scrobble.is_none());

        let later = snapshot_for(
            Some(podcast),
            PlaybackState::Playing,
            600.0,
            RepeatMode::None,
        );
        let a1 =
            scrobbler.process_snapshot_at(&later, t0 + Duration::from_secs(600), 1_700_000_600);
        assert!(a1.now_playing.is_none());
        assert!(a1.scrobble.is_none());
    }

    #[test]
    fn scrobble_threshold_uses_min_of_half_duration_and_240_seconds() {
        assert!((scrobble_threshold_secs(30.0, 50) - 15.0).abs() < f64::EPSILON);
        assert!((scrobble_threshold_secs(180.0, 50) - 90.0).abs() < f64::EPSILON);
        assert!((scrobble_threshold_secs(215.0, 50) - 107.5).abs() < f64::EPSILON);
        assert!((scrobble_threshold_secs(200.0, 95) - 190.0).abs() < 1e-9);
        assert!((scrobble_threshold_secs(480.0, 50) - 240.0).abs() < f64::EPSILON);
        assert!((scrobble_threshold_secs(600.0, 50) - 240.0).abs() < f64::EPSILON);
        assert!((scrobble_threshold_secs(1800.0, 50) - 240.0).abs() < f64::EPSILON);
    }

    #[test]
    fn strips_topic_suffix_and_joins_multiple_artists_or_falls_back_to_author() {
        assert_eq!(clean_artist_name("Radiohead - Topic"), "Radiohead");
        assert_eq!(clean_artist_name("  Daft Punk - Topic  "), "Daft Punk");
        assert_eq!(clean_artist_name("Björk - topic"), "Björk");
        assert_eq!(clean_artist_name("Boards of Canada"), "Boards of Canada");
        assert_eq!(clean_artist_name(" - Topic"), "");

        let mut track = sample_track("multi-artist", 240, VideoType::MusicAudio);
        track.artists = vec![
            Link {
                text: "Daft Punk - Topic".to_owned(),
                browse: None,
            },
            Link {
                text: "Pharrell Williams".to_owned(),
                browse: None,
            },
        ];
        assert_eq!(
            extract_artist(&track).as_deref(),
            Some("Daft Punk, Pharrell Williams")
        );

        track.artists.clear();
        track.author = "Justice - Topic".to_owned();
        assert_eq!(extract_artist(&track).as_deref(), Some("Justice"));
    }

    #[test]
    fn what_is_left_out_of_a_video_does_not_count() {
        // An intro and credits of a minute each leave two minutes of music
        let video = sample_track("video", 240, VideoType::MusicVideo);
        let at = |position| PlayerSnapshot {
            left_out: vec![(0.0, 60.0), (180.0, 240.0)],
            ..snapshot_for(
                Some(video.clone()),
                PlaybackState::Playing,
                position,
                RepeatMode::One,
            )
        };
        let settings = IntegrationsSettings {
            lastfm_percent: 95,
            ..enabled_settings()
        };
        let mut scrobbler =
            LastFmScrobbler::with_api_base_url(reqwest::Client::new(), "", &settings, None);
        let start = Instant::now();
        let mut play = |secs, position| {
            let now = start + Duration::from_secs(secs);
            scrobbler.process_snapshot_at(&at(position), now, 0)
        };

        assert!(play(0, 60.0).now_playing.is_some());
        assert!(play(110, 170.0).scrobble.is_none());
        assert!(play(116, 176.0).scrobble.is_some());
        // It repeats from where the music starts
        assert!(play(120, 60.0).now_playing.is_some());
        assert!(play(236, 176.0).scrobble.is_some());
    }

    #[test]
    fn accumulates_actual_playing_time_only_and_deduplicates_per_play_session() {
        let track_a = sample_track("track-a", 200, VideoType::MusicAudio); // threshold = 100s
        let track_b = sample_track("track-b", 200, VideoType::MusicAudio);

        let mut scrobbler = LastFmScrobbler::with_api_base_url(
            reqwest::Client::new(),
            LASTFM_API_URL,
            &enabled_settings(),
            Some("sk".to_owned()),
        );
        let t0 = Instant::now();

        // Start playing -> sends Now Playing once, does not scrobble yet.
        let a0 = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                0.0,
                RepeatMode::None,
            ),
            t0,
            1_700_000_000,
        );
        assert!(a0.now_playing.is_some());
        assert_eq!(a0.now_playing.as_ref().unwrap().artist, "Daft Punk");
        assert!(a0.scrobble.is_none());

        // Seek straight to 180s after only 10s of real playback -> must NOT scrobble!
        let a1 = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                180.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(10),
            1_700_000_010,
        );
        assert!(a1.now_playing.is_none());
        assert!(a1.scrobble.is_none());
        assert!((scrobbler.active_played_secs() - 10.0).abs() < 1e-6);

        // Pause for 500s -> paused wall time must NOT count toward scrobble threshold!
        let _ = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Paused,
                180.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(10),
            1_700_000_010,
        );
        let a_paused = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Paused,
                180.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(510),
            1_700_000_510,
        );
        assert!(a_paused.scrobble.is_none());
        assert!((scrobbler.active_played_secs() - 10.0).abs() < 1e-6);

        // Resume playing (still same session -> no duplicate Now Playing).
        let a_resume = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                20.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(510),
            1_700_000_510,
        );
        assert!(a_resume.now_playing.is_none());
        assert!(a_resume.scrobble.is_none());

        // Play 90 more seconds (total = 100s == threshold) -> scrobbles ONCE with original start timestamp.
        let a_scrobble = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                110.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(600),
            1_700_000_600,
        );
        let scrobbled = a_scrobble.scrobble.expect("should scrobble at threshold");
        assert_eq!(scrobbled.track.artist, "Daft Punk");
        assert_eq!(scrobbled.track.track, "Around the World");
        assert_eq!(scrobbled.timestamp, 1_700_000_000);
        assert!(scrobbler.active_scrobbled());

        // Continuing playback (or rewinding without RepeatMode::One) must NEVER double-scrobble.
        let a_dup1 = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                190.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(680),
            1_700_000_680,
        );
        assert!(a_dup1.scrobble.is_none());
        let a_dup2 = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                1.0,
                RepeatMode::None,
            ),
            t0 + Duration::from_secs(790),
            1_700_000_790,
        );
        assert!(a_dup2.scrobble.is_none());

        // Repeat-one restart from end of track -> resets session, sends Now Playing again, and allows a second scrobble.
        let _ = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                198.0,
                RepeatMode::One,
            ),
            t0 + Duration::from_secs(795),
            1_700_000_795,
        );
        let a_repeat_start = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a.clone()),
                PlaybackState::Playing,
                0.5,
                RepeatMode::One,
            ),
            t0 + Duration::from_secs(797),
            1_700_000_797,
        );
        assert!(a_repeat_start.now_playing.is_some());
        assert!(a_repeat_start.scrobble.is_none());
        assert!(!scrobbler.active_scrobbled());

        let a_repeat_scrobble = scrobbler.process_snapshot_at(
            &snapshot_for(
                Some(track_a),
                PlaybackState::Playing,
                105.0,
                RepeatMode::One,
            ),
            t0 + Duration::from_secs(902),
            1_700_000_902,
        );
        let repeat_scrobble = a_repeat_scrobble
            .scrobble
            .expect("repeat-one play should scrobble once after threshold");
        assert_eq!(repeat_scrobble.timestamp, 1_700_000_797);

        // Switching to a new track resets state and emits Now Playing for track B.
        let a_next = scrobbler.process_snapshot_at(
            &snapshot_for(Some(track_b), PlaybackState::Playing, 0.0, RepeatMode::None),
            t0 + Duration::from_secs(910),
            1_700_000_910,
        );
        assert!(a_next.now_playing.is_some());
        assert!(a_next.scrobble.is_none());
        assert!(!scrobbler.active_scrobbled());
    }

    #[test]
    fn pending_queue_caps_at_50_and_evicts_oldest() {
        let mut scrobbler = LastFmScrobbler::with_api_base_url(
            reqwest::Client::new(),
            LASTFM_API_URL,
            &enabled_settings(),
            Some("sk".to_owned()),
        );

        for i in 0..60_i64 {
            scrobbler.enqueue_pending(PendingScrobble {
                track: ScrobbleTrack {
                    artist: "Artist".to_owned(),
                    track: format!("Song {i}"),
                    album: None,
                    duration_secs: 180,
                },
                timestamp: 1_700_000_000 + i * 200,
            });
        }

        assert_eq!(scrobbler.pending_count(), MAX_PENDING_SCROBBLES);
        assert_eq!(
            scrobbler.pending_scrobbles().front().unwrap().track.track,
            "Song 10"
        );
        assert_eq!(
            scrobbler.pending_scrobbles().back().unwrap().track.track,
            "Song 59"
        );
    }

    async fn spawn_mock_lastfm(responses: Vec<(u16, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        let idx = Arc::new(AtomicUsize::new(0));
        let responses = Arc::new(responses);

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0_u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                captured_clone.lock().await.push(req);

                let current = idx.fetch_add(1, Ordering::SeqCst);
                let (status, body) = responses
                    .get(current)
                    .or_else(|| responses.last())
                    .cloned()
                    .unwrap_or((200, "{}".to_owned()));

                let reply = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });

        (format!("http://{addr}/2.0/"), captured)
    }

    #[tokio::test]
    async fn auth_token_and_session_exchange_parse_responses() {
        let (base_url, captured) = spawn_mock_lastfm(vec![
            (200, r#"{"token":"tok_abc123"}"#.to_owned()),
            (
                200,
                r#"{"session":{"name":"musicfan","key":"sk_secret_42","subscriber":0}}"#.to_owned(),
            ),
        ])
        .await;

        let client = reqwest::Client::new();
        let (token, auth_url) = get_auth_token_with_base(&client, &base_url, "my_key", "my_secret")
            .await
            .unwrap();
        assert_eq!(token, "tok_abc123");
        assert_eq!(
            auth_url,
            "https://www.last.fm/api/auth/?api_key=my_key&token=tok_abc123"
        );

        let (sk, username) =
            exchange_session_with_base(&client, &base_url, "my_key", "my_secret", &token)
                .await
                .unwrap();
        assert_eq!(sk, "sk_secret_42");
        assert_eq!(username, "musicfan");

        let requests = captured.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("method=auth.getToken"));
        assert!(requests[1].contains("method=auth.getSession"));
        assert!(requests[1].contains("token=tok_abc123"));
    }

    #[tokio::test]
    async fn transient_scrobble_failure_queues_and_flushes_when_service_recovers() {
        let (base_url, captured) = spawn_mock_lastfm(vec![
            // First attempt: Last.fm temporary backend error (code 16)
            (
                200,
                r#"{"error":16,"message":"Temporary error processing your request"}"#.to_owned(),
            ),
            // Second attempt: service recovered
            (
                200,
                r#"{"scrobbles":{"@attr":{"accepted":1,"ignored":0}}}"#.to_owned(),
            ),
        ])
        .await;

        let mut scrobbler = LastFmScrobbler::with_api_base_url(
            reqwest::Client::new(),
            base_url,
            &enabled_settings(),
            Some("sk_live".to_owned()),
        );

        scrobbler
            .submit_single_scrobble(PendingScrobble {
                track: ScrobbleTrack {
                    artist: "Daft Punk".to_owned(),
                    track: "Around the World".to_owned(),
                    album: Some("Homework".to_owned()),
                    duration_secs: 200,
                },
                timestamp: 1_700_000_000,
            })
            .await;

        assert_eq!(scrobbler.pending_count(), 1);
        assert!(scrobbler.last_error().is_some());

        let flushed = scrobbler.flush_pending().await.unwrap();
        assert_eq!(flushed, 1);
        assert_eq!(scrobbler.pending_count(), 0);
        assert!(scrobbler.last_error().is_none());

        let requests = captured.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(requests[1].contains("method=track.scrobble"));
        assert!(requests[1].contains("artist=Daft+Punk"));
        assert!(requests[1].contains("format=json"));
    }

    #[tokio::test]
    async fn another_account_does_not_get_the_plays_before_it() {
        let (base_url, captured) = spawn_mock_lastfm(vec![(200, "{}".to_owned())]).await;
        let mut scrobbler = LastFmScrobbler::with_api_base_url(
            reqwest::Client::new(),
            base_url,
            &enabled_settings(),
            Some("sk_old".to_owned()),
        );
        scrobbler.session_invalid = true;
        scrobbler.enqueue_pending(PendingScrobble {
            track: ScrobbleTrack {
                artist: "Daft Punk".to_owned(),
                track: "Aerodynamic".to_owned(),
                album: None,
                duration_secs: 200,
            },
            timestamp: 1_700_000_000,
        });

        let track = sample_track("now", 200, VideoType::MusicAudio);
        let playing = snapshot_for(Some(track), PlaybackState::Playing, 0.0, RepeatMode::None);
        scrobbler.update(&playing).await;
        scrobbler.set_session_key(Some("sk_new".to_owned()));
        scrobbler.update(&playing).await;

        let requests = captured.lock().await;
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("sk=sk_new"));
        assert!(requests[0].contains("method=track.updateNowPlaying"));
    }
}

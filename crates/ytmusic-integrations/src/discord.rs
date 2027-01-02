//! Cross-platform Discord Rich Presence integration.
//!
//! Runs Discord IPC communication on a dedicated background worker thread so
//! playback updates from the UI never block. Handles automatic reconnection
//! with exponential backoff (`5s -> 15s -> 30s`), UTF-8 safe field clamping,
//! HTTPS artwork validation, and clean shutdown on exit or disable.

use crate::types::IntegrationEvent;
use discord_rich_presence::{DiscordIpc, DiscordIpcClient, activity};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::UnboundedSender;
use url::Url;
use ytmusic_core::{PlaybackState, PlayerSnapshot, Thumbnail, Track};

/// Default public Discord Application ID for YTMusic.
///
/// Users or packagers can override this either by passing `Some(app_id)` to
/// [`DiscordPresence::new`] or by setting `YTMUSIC_DISCORD_APP_ID`.
pub const DEFAULT_DISCORD_APP_ID: &str = "1587925702219661374";

/// Environment variable checked when no explicit application ID is provided.
pub const ENV_DISCORD_APP_ID: &str = "YTMUSIC_DISCORD_APP_ID";

/// Minimum character count required by Discord for Rich Presence text fields.
pub const MIN_DISCORD_TEXT_CHARS: usize = 2;

/// Maximum UTF-8 byte length allowed by Discord for Rich Presence text fields.
pub const MAX_DISCORD_TEXT_BYTES: usize = 128;

/// Maximum byte length allowed by Discord for Rich Presence image asset URLs.
pub const MAX_DISCORD_IMAGE_URL_BYTES: usize = 256;

/// Target square artwork size requested for Google-hosted album thumbnails.
pub const DISCORD_THUMB_SIZE: u32 = 512;

/// Label shown on the optional Rich Presence watch button.
pub const WATCH_BUTTON_LABEL: &str = "Listen on YouTube Music";

/// Exponential reconnect backoff schedule in seconds: 5s -> 15s -> 30s.
pub const RECONNECT_BACKOFF_SECS: [u64; 3] = [5, 15, 30];

/// Maximum timestamp drift (seconds) treated as unchanged playback progression.
const TIMESTAMP_EQUIVALENCE_TOLERANCE_SECS: i64 = 2;

const ZERO_WIDTH_SPACE: char = '\u{200B}';
const ELLIPSIS: &str = "…";
const FALLBACK_TRACK_TITLE: &str = "Unknown Track";
const FALLBACK_APP_NAME: &str = "YouTube Music";
/// A pause that lasts longer is not worth showing.
const PAUSE_SHOWN: Duration = Duration::from_secs(30);
/// Only sending something tells whether Discord is still there.
const SEND_AGAIN_AFTER: Duration = Duration::from_secs(15);

const PICTURES: &str = "https://raw.githubusercontent.com/ryanbarlow97/YTMusic/main/assets/discord";

/// Resolve the Discord Application ID from an explicit override, environment
/// variable (`YTMUSIC_DISCORD_APP_ID`), or [`DEFAULT_DISCORD_APP_ID`].
pub fn resolve_app_id(app_id: Option<&str>) -> String {
    resolve_app_id_with(app_id, |key| std::env::var(key).ok())
}

fn resolve_app_id_with<F>(app_id: Option<&str>, env_lookup: F) -> String
where
    F: FnOnce(&str) -> Option<String>,
{
    if let Some(id) = app_id.map(str::trim).filter(|s| !s.is_empty()) {
        return id.to_owned();
    }
    if let Some(env_id) = env_lookup(ENV_DISCORD_APP_ID) {
        let trimmed = env_id.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    DEFAULT_DISCORD_APP_ID.to_owned()
}

/// Returns the reconnect backoff duration for the given zero-based failure step.
#[must_use]
pub fn reconnect_backoff(step: usize) -> Duration {
    let idx = step.min(RECONNECT_BACKOFF_SECS.len() - 1);
    Duration::from_secs(RECONNECT_BACKOFF_SECS[idx])
}

/// Sanitize a string for Discord Rich Presence text fields (`details`, `state`,
/// `large_text`).
///
/// - Collapses control characters and surrounding whitespace.
/// - Returns `None` if nothing remains after trimming.
/// - Pads 1-character strings with a zero-width space so the result always has
///   at least [`MIN_DISCORD_TEXT_CHARS`] characters (and at least 2 bytes).
/// - Truncates safely at a UTF-8 character boundary so the result never exceeds
///   [`MAX_DISCORD_TEXT_BYTES`] bytes.
#[must_use]
pub fn sanitize_discord_text(raw: &str) -> Option<String> {
    clamp_discord_text(raw, MAX_DISCORD_TEXT_BYTES)
}

fn clamp_discord_text(raw: &str, max_bytes: usize) -> Option<String> {
    let normalized = normalize_whitespace(raw);
    if normalized.is_empty() {
        return None;
    }

    let mut out = if normalized.len() <= max_bytes {
        normalized
    } else {
        truncate_utf8_with_ellipsis(&normalized, max_bytes)
    };

    while out.chars().count() < MIN_DISCORD_TEXT_CHARS || out.len() < MIN_DISCORD_TEXT_CHARS {
        if out.len() + ZERO_WIDTH_SPACE.len_utf8() <= max_bytes {
            out.push(ZERO_WIDTH_SPACE);
        } else if out.len() < max_bytes {
            out.push(' ');
        } else {
            break;
        }
    }

    Some(out)
}

fn normalize_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;

    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }

    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn truncate_utf8_with_ellipsis(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    if max_bytes <= ELLIPSIS.len() {
        let end = floor_char_boundary(s, max_bytes);
        return s[..end].to_owned();
    }

    let budget = max_bytes - ELLIPSIS.len();
    let end = floor_char_boundary(s, budget);
    let prefix = s[..end].trim_end();
    let kept = if prefix.is_empty() { &s[..end] } else { prefix };

    let mut out = String::with_capacity(kept.len() + ELLIPSIS.len());
    out.push_str(kept);
    out.push_str(ELLIPSIS);
    out
}

/// Validate and optionally resize an artwork thumbnail URL for Discord Rich
/// Presence.
///
/// Only public `https://` URLs without embedded credentials are accepted.
/// Local `file://` URLs, filesystem paths, `http://` URLs, and loopback hosts
/// are rejected because Discord's media proxy cannot fetch them.
///
/// Google-hosted thumbnails (`googleusercontent.com`, `ggpht.com`) have their
/// dimension suffix normalized to `=w{size}-h{size}-l90-rj`.
#[must_use]
pub fn sized_thumb(raw_url: &str, size: u32) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }

    let host = parsed.host_str()?;
    if host.is_empty() || is_non_public_host(host) {
        return None;
    }

    resize_google_thumb(&mut parsed, size);

    if parsed.as_str().len() > MAX_DISCORD_IMAGE_URL_BYTES {
        parsed.set_fragment(None);
        parsed.set_query(None);
    }

    let final_url: String = parsed.into();
    if final_url.len() <= MAX_DISCORD_IMAGE_URL_BYTES {
        Some(final_url)
    } else {
        None
    }
}

fn is_non_public_host(host: &str) -> bool {
    let normalized = host.trim_matches(['[', ']']);
    if normalized.eq_ignore_ascii_case("localhost")
        || normalized.to_ascii_lowercase().ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = normalized.parse::<std::net::IpAddr>() {
        return ip.is_loopback() || ip.is_unspecified();
    }
    false
}

fn resize_google_thumb(url: &mut Url, size: u32) {
    if size == 0 {
        return;
    }
    let Some(host) = url.host_str() else {
        return;
    };
    let host_lower = host.to_ascii_lowercase();
    let is_google_img = host_lower == "googleusercontent.com"
        || host_lower.ends_with(".googleusercontent.com")
        || host_lower == "ggpht.com"
        || host_lower.ends_with(".ggpht.com");
    if !is_google_img {
        return;
    }

    let path = url.path().to_owned();
    let last_slash = path.rfind('/').map_or(0, |idx| idx + 1);
    let last_segment = &path[last_slash..];
    let Some(eq_rel) = last_segment.rfind('=') else {
        return;
    };

    let params = &last_segment[eq_rel + 1..];
    let is_size_directive = params.split('-').next().is_some_and(|token| {
        let mut chars = token.chars();
        matches!(chars.next(), Some('w' | 'h' | 's'))
            && chars.next().is_some_and(|c| c.is_ascii_digit())
    });

    if is_size_directive {
        let eq_abs = last_slash + eq_rel;
        let resized_path = format!("{}=w{size}-h{size}-l90-rj", &path[..eq_abs]);
        url.set_path(&resized_path);
    }
}

/// Select the highest-resolution Discord-safe `https://` thumbnail from a
/// track's thumbnail list, skipping any `file://` or invalid entries.
#[must_use]
pub fn select_safe_thumbnail(thumbnails: &[Thumbnail]) -> Option<String> {
    thumbnails
        .iter()
        .filter_map(|thumb| {
            let safe = sized_thumb(&thumb.url, DISCORD_THUMB_SIZE)?;
            let area = u64::from(thumb.width).saturating_mul(u64::from(thumb.height));
            Some((area, safe))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, url)| url)
}

/// Build a safe YouTube Music watch URL for a track ID if the ID is well-formed.
#[must_use]
pub fn watch_button_url(video_id: &str) -> Option<String> {
    let id = video_id.trim();
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(format!("https://music.youtube.com/watch?v={id}"))
}

fn format_artists(track: &Track) -> String {
    let joined: Vec<&str> = track
        .artists
        .iter()
        .map(|link| link.text.trim())
        .filter(|name| !name.is_empty())
        .collect();

    if !joined.is_empty() {
        joined.join(", ")
    } else {
        track.author.trim().to_owned()
    }
}

/// The channel or the album that is behind a name.
fn page_url(of: &str, id: Option<&str>) -> Option<String> {
    let id = id.map(str::trim).filter(|id| {
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        !id.is_empty() && id.len() <= 64 && id.bytes().all(is_plain)
    })?;
    Some(format!("https://music.youtube.com/{of}/{id}"))
}

/// Sanitized, ready-to-send Discord Rich Presence payload derived from a
/// [`PlayerSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresencePayload {
    pub is_playing: bool,
    pub details: String,
    pub details_url: Option<String>,
    pub state: String,
    pub state_url: Option<String>,
    pub large_image: String,
    pub large_text: Option<String>,
    pub large_url: Option<String>,
    pub timestamps: Option<(i64, i64)>,
    pub button_url: Option<String>,
}

impl PresencePayload {
    /// Build a [`PresencePayload`] from a [`PlayerSnapshot`].
    ///
    /// Returns `None` when no track is loaded or playback is [`PlaybackState::Stopped`].
    #[must_use]
    pub fn from_snapshot(snapshot: &PlayerSnapshot, show_buttons: bool) -> Option<Self> {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        Self::from_snapshot_at(snapshot, show_buttons, now_secs)
    }

    fn from_snapshot_at(
        snapshot: &PlayerSnapshot,
        show_buttons: bool,
        now_secs: f64,
    ) -> Option<Self> {
        if snapshot.state == PlaybackState::Stopped {
            return None;
        }
        let track = snapshot.track.as_ref()?;

        let details =
            sanitize_discord_text(&track.title).unwrap_or_else(|| FALLBACK_TRACK_TITLE.to_owned());

        let artists_raw = format_artists(track);
        let state =
            sanitize_discord_text(&artists_raw).unwrap_or_else(|| FALLBACK_APP_NAME.to_owned());

        let details_url = watch_button_url(&track.id);
        let artist = track
            .artists
            .iter()
            .find_map(|artist| artist.browse.as_ref());
        let artist = artist.map(|browse| browse.id.as_str());
        let state_url = page_url("channel", artist.or(track.channel_id.as_deref()));

        let large_image = select_safe_thumbnail(&track.thumbnails)
            .unwrap_or_else(|| format!("{PICTURES}/logo.png"));
        let album = track.album.as_ref();
        let large_text = album.and_then(|album| sanitize_discord_text(&album.text));
        let album = album.and_then(|album| album.browse.as_ref());
        let large_url = page_url("browse", album.map(|browse| browse.id.as_str()));

        let timestamps = if snapshot.state == PlaybackState::Playing
            && snapshot.duration_secs > 0.0
            && snapshot.duration_secs.is_finite()
            && !track.is_live
        {
            let pos = if snapshot.position_secs.is_finite() {
                snapshot.position_secs.clamp(0.0, snapshot.duration_secs)
            } else {
                0.0
            };
            let start_secs = (now_secs - pos).round() as i64;
            let duration_secs = snapshot.duration_secs.round().max(1.0) as i64;
            let end_secs = start_secs.saturating_add(duration_secs);
            Some((start_secs, end_secs))
        } else {
            None
        };

        let button_url = details_url.clone().filter(|_| show_buttons);

        Some(Self {
            is_playing: snapshot.state == PlaybackState::Playing,
            details,
            details_url,
            state,
            state_url,
            large_image,
            large_text,
            large_url,
            timestamps,
            button_url,
        })
    }

    /// Returns `true` when two payloads represent the same Discord Rich Presence
    /// state within a small timestamp jitter tolerance, avoiding redundant IPC
    /// updates on every playback progress tick.
    #[must_use]
    pub fn is_equivalent(&self, other: &Self) -> bool {
        let without_times = |payload: &Self| Self {
            timestamps: None,
            ..payload.clone()
        };
        if without_times(self) != without_times(other) {
            return false;
        }

        match (self.timestamps, other.timestamps) {
            (None, None) => true,
            (Some((s1, e1)), Some((s2, e2))) => {
                s1.abs_diff(s2) <= TIMESTAMP_EQUIVALENCE_TOLERANCE_SECS as u64
                    && e1.abs_diff(e2) <= TIMESTAMP_EQUIVALENCE_TOLERANCE_SECS as u64
            }
            _ => false,
        }
    }

    /// Convert this payload into a `discord-rich-presence` [`activity::Activity`].
    #[must_use]
    pub fn to_activity(&self) -> activity::Activity<'_> {
        let (sign, doing) = if self.is_playing {
            ("playing", "Playing")
        } else {
            ("paused", "Paused")
        };
        let mut assets = activity::Assets::new()
            .large_image(self.large_image.as_str())
            .small_image(format!("{PICTURES}/{sign}.png"))
            .small_text(doing);
        if let Some(text) = self.large_text.as_deref() {
            assets = assets.large_text(text);
        }
        if let Some(url) = self.large_url.as_deref() {
            assets = assets.large_url(url);
        }
        let mut act = activity::Activity::new()
            .activity_type(activity::ActivityType::Listening)
            // The list of friends says who is listened to
            .status_display_type(activity::StatusDisplayType::State)
            .details(self.details.as_str())
            .state(self.state.as_str())
            .assets(assets);
        if let Some(url) = self.details_url.as_deref() {
            act = act.details_url(url);
        }
        if let Some(url) = self.state_url.as_deref() {
            act = act.state_url(url);
        }

        if let Some((start, end)) = self.timestamps {
            act = act.timestamps(activity::Timestamps::new().start(start).end(end));
        }

        if let Some(url) = self.button_url.as_deref() {
            act = act.buttons(vec![activity::Button::new(WATCH_BUTTON_LABEL, url)]);
        }

        act
    }
}

struct WorkerState {
    /// Nothing is shown without it.
    desired: Option<PresencePayload>,
    /// When a pause has been shown for long enough.
    until: Option<Instant>,
    reset_backoff: bool,
    shutdown: bool,
}

/// Non-blocking cross-platform Discord Rich Presence manager.
///
/// Spawns a lightweight background worker thread that owns the Discord IPC
/// connection, performs automatic reconnection with exponential backoff
/// (`5s -> 15s -> 30s`), and cleans up the presence on [`DiscordPresence::shutdown`]
/// or [`Drop`].
pub struct DiscordPresence {
    app_id: String,
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    connected: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl DiscordPresence {
    /// Start a new Discord Rich Presence worker.
    ///
    /// Uses `app_id` when non-empty, otherwise checks `YTMUSIC_DISCORD_APP_ID`,
    /// falling back to [`DEFAULT_DISCORD_APP_ID`]. Connection errors, and their end,
    /// go to `events`.
    #[must_use]
    pub fn new(app_id: Option<&str>, events: UnboundedSender<IntegrationEvent>) -> Self {
        let app_id = resolve_app_id(app_id);
        let id = app_id.clone();
        let connect = move || RpcClient::connect(&id);
        Self::start(app_id, connect, events, SEND_AGAIN_AFTER)
    }

    fn start(
        app_id: String,
        connect: impl Fn() -> Result<RpcClient, String> + Send + 'static,
        events: UnboundedSender<IntegrationEvent>,
        send_again_after: Duration,
    ) -> Self {
        let shared = Arc::new((
            Mutex::new(WorkerState {
                desired: None,
                until: None,
                reset_backoff: false,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let connected = Arc::new(AtomicBool::new(false));

        let worker_shared = Arc::clone(&shared);
        let worker_connected = Arc::clone(&connected);
        let worker_events = events.clone();

        let handle = match thread::Builder::new()
            .name("ytmusic-discord-rpc".to_owned())
            .spawn(move || {
                run_worker(
                    connect,
                    worker_shared,
                    worker_connected,
                    worker_events,
                    send_again_after,
                );
            }) {
            Ok(h) => Some(h),
            Err(err) => {
                tracing::warn!("failed to spawn Discord Rich Presence worker: {err}");
                let why = format!("worker spawn failed: {err}");
                let _ = events.send(IntegrationEvent::DiscordChanged(Some(why)));
                None
            }
        };

        Self {
            app_id,
            shared,
            connected,
            worker: Mutex::new(handle),
        }
    }

    /// Returns the resolved Discord Application ID in use by this instance.
    #[must_use]
    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    /// Returns `true` if the worker currently holds an active Discord IPC connection.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Queue a non-blocking presence update from the latest [`PlayerSnapshot`].
    ///
    /// When `enabled` is `false`, `snapshot.track` is `None`, or playback is
    /// [`PlaybackState::Stopped`], the worker clears any active presence and
    /// disconnects cleanly.
    pub fn update(&self, snapshot: &PlayerSnapshot, enabled: bool, show_buttons: bool) {
        let shown = || PresencePayload::from_snapshot(snapshot, show_buttons);
        let next_desired = enabled.then(shown).flatten();

        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            return;
        }

        let was_clear = state.desired.is_none();
        let unchanged = match (&state.desired, &next_desired) {
            (None, None) => true,
            (Some(prev), Some(next)) => prev.is_equivalent(next),
            _ => false,
        };

        if unchanged {
            return;
        }

        if was_clear && next_desired.is_some() {
            state.reset_backoff = true;
        }
        state.until = match (&state.desired, &next_desired) {
            (_, None) => None,
            (_, Some(next)) if next.is_playing => None,
            // Still the same pause
            (Some(prev), Some(next))
                if !prev.is_playing && prev.details_url == next.details_url =>
            {
                state.until
            }
            _ => Some(Instant::now() + PAUSE_SHOWN),
        };
        state.desired = next_desired;
        drop(state);
        cvar.notify_one();
    }

    /// Connects at once if there is something to show, however long the wait was to be.
    pub fn try_again(&self) {
        let (lock, cvar) = &*self.shared;
        lock.lock().unwrap_or_else(|e| e.into_inner()).reset_backoff = true;
        cvar.notify_one();
    }

    /// Clear any active presence, disconnect from Discord IPC, and join the
    /// background worker thread cleanly. Idempotent.
    pub fn shutdown(&self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            state.desired = None;
            cvar.notify_all();
        }

        let handle = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();

        if let Some(handle) = handle
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn disconnect_client(client: &mut Option<RpcClient>, connected: &AtomicBool) {
    if let Some(mut rpc) = client.take() {
        let _ = rpc.clear_activity();
        let _ = rpc.close();
    }
    connected.store(false, Ordering::Release);
}

/// Waits until something else is asked for, or until then.
fn wait<'a>(
    signal: &Condvar,
    state: MutexGuard<'a, WorkerState>,
    until: Instant,
) -> MutexGuard<'a, WorkerState> {
    let left = until.saturating_duration_since(Instant::now());
    let waited = signal.wait_timeout(state, left);
    waited.unwrap_or_else(|e| e.into_inner()).0
}

fn run_worker(
    connect: impl Fn() -> Result<RpcClient, String>,
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    connected: Arc<AtomicBool>,
    events: UnboundedSender<IntegrationEvent>,
    send_again_after: Duration,
) {
    let mut client: Option<RpcClient> = None;
    let mut last_sent: Option<(PresencePayload, Instant)> = None;
    let mut backoff_step: usize = 0;
    let mut next_retry_at: Option<Instant> = None;

    let mut told: Option<String> = None;
    let mut tell = |error: Option<String>| {
        if error != told {
            told.clone_from(&error);
            let _ = events.send(IntegrationEvent::DiscordChanged(error));
        }
    };

    let (lock, cvar) = &*shared;

    loop {
        let desired = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.shutdown {
                    drop(state);
                    disconnect_client(&mut client, &connected);
                    return;
                }

                if state.reset_backoff {
                    state.reset_backoff = false;
                    backoff_step = 0;
                    next_retry_at = None;
                }

                let until = state.until;
                let is_shown = until.is_none_or(|until| until > Instant::now());
                let wanted = state.desired.as_ref().filter(|_| is_shown);
                match wanted {
                    None => {
                        if client.is_some() {
                            break None;
                        }
                        backoff_step = 0;
                        next_retry_at = None;
                        tell(None);
                        state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                    Some(payload) => {
                        let deadline = if client.is_some() {
                            last_sent
                                .as_ref()
                                .filter(|(sent, _)| sent.is_equivalent(payload))
                                .map(|(_, at)| *at + send_again_after)
                        } else {
                            next_retry_at
                        };
                        match deadline.filter(|deadline| *deadline > Instant::now()) {
                            Some(deadline) => {
                                let until = until.map_or(deadline, |until| until.min(deadline));
                                state = wait(cvar, state, until);
                            }
                            None => break Some(payload.clone()),
                        }
                    }
                }
            }
        };

        match desired {
            None => {
                disconnect_client(&mut client, &connected);
                last_sent = None;
                backoff_step = 0;
                next_retry_at = None;
                tracing::debug!("Discord Rich Presence cleared and disconnected");
            }
            Some(payload) => {
                if client.is_none() {
                    match connect() {
                        Ok(rpc) => {
                            client = Some(rpc);
                            last_sent = None;
                            backoff_step = 0;
                            next_retry_at = None;
                            connected.store(true, Ordering::Release);
                            tracing::info!("Connected to Discord Rich Presence IPC");
                        }
                        Err(err) => {
                            let delay = reconnect_backoff(backoff_step);
                            backoff_step = (backoff_step + 1).min(RECONNECT_BACKOFF_SECS.len() - 1);
                            next_retry_at = Some(Instant::now() + delay);
                            connected.store(false, Ordering::Release);
                            tracing::debug!(
                                "Discord IPC unavailable ({err}); retrying in {}s",
                                delay.as_secs()
                            );
                            tell(Some(err));
                            continue;
                        }
                    }
                }

                if let Some(rpc) = client.as_mut() {
                    let act = payload.to_activity();
                    match rpc.set_activity(act) {
                        Ok(()) => {
                            last_sent = Some((payload, Instant::now()));
                            backoff_step = 0;
                            next_retry_at = None;
                            tell(None);
                        }
                        Err(err) => {
                            tracing::debug!(
                                "Discord Rich Presence send failed ({err}); dropping connection"
                            );
                            if let Some(mut stale) = client.take() {
                                let _ = stale.close();
                            }
                            last_sent = None;
                            connected.store(false, Ordering::Release);
                            let delay = reconnect_backoff(backoff_step);
                            backoff_step = (backoff_step + 1).min(RECONNECT_BACKOFF_SECS.len() - 1);
                            next_retry_at = Some(Instant::now() + delay);
                            tell(Some(err.to_string()));
                        }
                    }
                }
            }
        }
    }
}

/// Unified Discord IPC transport backed by `discord-rich-presence`, with an
/// extra Unix socket discovery fallback for Flatpak and non-standard runtime
/// layouts (such as `/app/com.discordapp.Discord` or `/tmp`).
enum RpcClient {
    Standard(DiscordIpcClient),
    #[cfg(unix)]
    UnixFallback(unix_ipc::UnixFallbackIpc),
}

fn verified_handshake<C: DiscordIpc>(client: &mut C) -> Result<(), String> {
    client
        .send(
            serde_json::json!({
                "v": 1,
                "client_id": client.get_client_id(),
            }),
            0,
        )
        .map_err(|e| e.to_string())?;

    let (op, reply) = client.recv().map_err(|e| e.to_string())?;
    if op == 2 {
        let code = reply.get("code").and_then(serde_json::Value::as_i64);
        let msg = reply
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("connection closed by Discord");
        if code == Some(4000) || msg.to_ascii_lowercase().contains("invalid client id") {
            return Err(format!(
                "Discord rejected Application ID ({msg}). Set a valid Discord Application ID in Settings or YTMUSIC_DISCORD_APP_ID."
            ));
        }
        return Err(format!("Discord closed IPC handshake ({msg})"));
    }
    if reply.get("evt").and_then(serde_json::Value::as_str) == Some("ERROR") {
        let msg = reply
            .pointer("/data/message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("handshake rejected");
        return Err(format!("Discord IPC error: {msg}"));
    }
    Ok(())
}

impl RpcClient {
    fn connect(app_id: &str) -> Result<Self, String> {
        #[cfg(unix)]
        let discovered_sockets = {
            let sockets = unix_ipc::discover_ipc_sockets();
            if sockets.is_empty() {
                return Err("Discord is not running (no IPC socket found)".to_owned());
            }
            sockets
        };

        let mut standard = DiscordIpcClient::new(app_id);
        match standard.connect_ipc() {
            Ok(()) => match verified_handshake(&mut standard) {
                Ok(()) => Ok(Self::Standard(standard)),
                Err(err) => {
                    let _ = standard.close();
                    Err(err)
                }
            },
            Err(_primary_err) => {
                #[cfg(unix)]
                {
                    unix_ipc::UnixFallbackIpc::connect_any(app_id, &discovered_sockets)
                        .map(Self::UnixFallback)
                }
                #[cfg(not(unix))]
                {
                    Err(_primary_err.to_string())
                }
            }
        }
    }

    fn set_activity(
        &mut self,
        payload: activity::Activity<'_>,
    ) -> Result<(), discord_rich_presence::error::Error> {
        match self {
            Self::Standard(c) => c.set_activity(payload),
            #[cfg(unix)]
            Self::UnixFallback(c) => c.set_activity(payload),
        }
    }

    fn clear_activity(&mut self) -> Result<(), discord_rich_presence::error::Error> {
        match self {
            Self::Standard(c) => c.clear_activity(),
            #[cfg(unix)]
            Self::UnixFallback(c) => c.clear_activity(),
        }
    }

    fn close(&mut self) -> Result<(), discord_rich_presence::error::Error> {
        match self {
            Self::Standard(c) => c.close(),
            #[cfg(unix)]
            Self::UnixFallback(c) => c.close(),
        }
    }
}

#[cfg(unix)]
mod unix_ipc {
    use discord_rich_presence::{DiscordIpc, error::Error};
    use serde_json::json;
    use std::collections::HashSet;
    use std::io::{Read, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    const IPC_IO_TIMEOUT: Duration = Duration::from_secs(5);
    const ENV_KEYS: [&str; 4] = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"];

    const RUNTIME_SUBPATHS: [&str; 10] = [
        "",
        "app/com.discordapp.Discord",
        "app/com.discordapp.DiscordCanary",
        "app/com.discordapp.DiscordPTB",
        ".flatpak/com.discordapp.Discord/xdg-run",
        ".flatpak/com.discordapp.DiscordCanary/xdg-run",
        ".flatpak/com.discordapp.DiscordPTB/xdg-run",
        "snap.discord",
        "snap.discord-canary",
        "snap.discord-ptb",
    ];

    const DIRECT_FLATPAK_DIRS: [&str; 3] = [
        "/app/com.discordapp.Discord",
        "/app/com.discordapp.DiscordCanary",
        "/app/com.discordapp.DiscordPTB",
    ];

    pub(super) fn candidate_dirs_with<F>(env_lookup: F) -> Vec<PathBuf>
    where
        F: Fn(&str) -> Option<String>,
    {
        let in_snap = env_lookup("SNAP").is_some();
        let mut bases: Vec<PathBuf> = Vec::new();
        let mut seen_bases: HashSet<PathBuf> = HashSet::new();

        for key in ENV_KEYS {
            if let Some(val) = env_lookup(key) {
                let base = if in_snap && key == "XDG_RUNTIME_DIR" {
                    val.rsplit_once('/')
                        .map_or_else(|| PathBuf::from(&val), |(parent, _)| PathBuf::from(parent))
                } else {
                    PathBuf::from(val)
                };
                if !base.as_os_str().is_empty() && seen_bases.insert(base.clone()) {
                    bases.push(base);
                }
            }
        }

        let tmp_fallback = PathBuf::from("/tmp");
        if seen_bases.insert(tmp_fallback.clone()) {
            bases.push(tmp_fallback);
        }

        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut seen_dirs: HashSet<PathBuf> = HashSet::new();

        for base in &bases {
            for sub in RUNTIME_SUBPATHS {
                let dir = if sub.is_empty() {
                    base.clone()
                } else {
                    base.join(sub)
                };
                if seen_dirs.insert(dir.clone()) {
                    dirs.push(dir);
                }
            }
        }

        for direct in DIRECT_FLATPAK_DIRS {
            let dir = PathBuf::from(direct);
            if seen_dirs.insert(dir.clone()) {
                dirs.push(dir);
            }
        }

        dirs
    }

    pub(super) fn discover_ipc_sockets() -> Vec<PathBuf> {
        let dirs = candidate_dirs_with(|key| std::env::var(key).ok());
        let mut sockets = Vec::new();

        for dir in dirs {
            if !dir.is_dir() {
                continue;
            }
            for index in 0..10 {
                let candidate = dir.join(format!("discord-ipc-{index}"));
                if candidate.exists() {
                    sockets.push(candidate);
                }
            }
        }

        sockets
    }

    pub(super) struct UnixFallbackIpc {
        client_id: String,
        socket: Option<UnixStream>,
    }

    impl UnixFallbackIpc {
        pub(super) fn connect_any(client_id: &str, sockets: &[PathBuf]) -> Result<Self, String> {
            if sockets.is_empty() {
                return Err("Discord is not running (no IPC socket found)".to_owned());
            }

            let mut last_err = "Failed to connect to Discord IPC socket".to_owned();
            for path in sockets {
                match UnixStream::connect(path) {
                    Ok(stream) => {
                        let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
                        let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
                        let mut client = Self {
                            client_id: client_id.to_owned(),
                            socket: Some(stream),
                        };
                        match super::verified_handshake(&mut client) {
                            Ok(()) => return Ok(client),
                            Err(err) => {
                                let _ = client.close();
                                last_err = err;
                            }
                        }
                    }
                    Err(err) => {
                        last_err = format!("Failed to connect to Discord IPC: {err}");
                    }
                }
            }

            Err(last_err)
        }
    }

    impl DiscordIpc for UnixFallbackIpc {
        fn get_client_id(&self) -> &str {
            &self.client_id
        }

        fn connect_ipc(&mut self) -> Result<(), Error> {
            let sockets = discover_ipc_sockets();
            if sockets.is_empty() {
                return Err(Error::IPCNotFound);
            }
            for path in sockets {
                if let Ok(stream) = UnixStream::connect(&path) {
                    let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
                    self.socket = Some(stream);
                    return Ok(());
                }
            }
            Err(Error::IPCConnectionFailed)
        }

        fn write(&mut self, data: &[u8]) -> Result<(), Error> {
            let socket = self.socket.as_mut().ok_or(Error::NotConnected)?;
            socket.write_all(data).map_err(Error::WriteError)
        }

        fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
            let socket = self.socket.as_mut().ok_or(Error::NotConnected)?;
            socket.read_exact(buffer).map_err(Error::ReadError)
        }

        fn close(&mut self) -> Result<(), Error> {
            let _ = self.send(json!({}), 2);
            let mut socket = self.socket.take().ok_or(Error::NotConnected)?;
            let _ = socket.flush();
            let _ = socket.shutdown(Shutdown::Both);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;
    use ytmusic_core::{BrowseTarget, LikeStatus, Link, VideoType};

    fn sample_track(title: &str, artist: &str, thumbs: Vec<Thumbnail>) -> Track {
        Track {
            id: "dQw4w9WgXcQ".to_owned(),
            title: title.to_owned(),
            author: artist.to_owned(),
            artists: vec![Link {
                text: artist.to_owned(),
                browse: None,
            }],
            album: Some(Link {
                text: "Sample Album".to_owned(),
                browse: None,
            }),
            channel_id: None,
            duration_seconds: 212,
            thumbnails: thumbs,
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    // -----------------------------------------------------------------------
    // String UTF-8 clamping tests (min 2 chars, max 128 bytes)
    // -----------------------------------------------------------------------

    #[test]
    fn sanitize_rejects_empty_and_whitespace() {
        assert_eq!(sanitize_discord_text(""), None);
        assert_eq!(sanitize_discord_text("   \t\r\n  "), None);
        assert_eq!(sanitize_discord_text("\0\x07\x1b"), None);
    }

    #[test]
    fn sanitize_pads_single_char_ascii_and_multibyte_titles() {
        let ascii = sanitize_discord_text("A").expect("1-char ASCII should be padded");
        assert!(ascii.chars().count() >= MIN_DISCORD_TEXT_CHARS);
        assert!(ascii.len() >= 2 && ascii.len() <= MAX_DISCORD_TEXT_BYTES);
        assert!(ascii.starts_with('A'));

        let latin = sanitize_discord_text("é").expect("1-char 2-byte UTF-8 should be padded");
        assert!(latin.chars().count() >= MIN_DISCORD_TEXT_CHARS);
        assert!(latin.len() <= MAX_DISCORD_TEXT_BYTES);

        let cjk = sanitize_discord_text("あ").expect("1-char 3-byte CJK should be padded");
        assert!(cjk.chars().count() >= MIN_DISCORD_TEXT_CHARS);
        assert!(cjk.len() <= MAX_DISCORD_TEXT_BYTES);

        let emoji = sanitize_discord_text("🎵").expect("1-char 4-byte emoji should be padded");
        assert!(emoji.chars().count() >= MIN_DISCORD_TEXT_CHARS);
        assert!(emoji.len() <= MAX_DISCORD_TEXT_BYTES);
    }

    #[test]
    fn sanitize_preserves_valid_boundaries_and_collapses_control_chars() {
        assert_eq!(sanitize_discord_text("OK").as_deref(), Some("OK"));
        assert_eq!(
            sanitize_discord_text("  Track\n\tTitle\r  ").as_deref(),
            Some("Track Title")
        );

        let exact_ascii = "a".repeat(MAX_DISCORD_TEXT_BYTES);
        let out_ascii = sanitize_discord_text(&exact_ascii).unwrap();
        assert_eq!(out_ascii.len(), MAX_DISCORD_TEXT_BYTES);
        assert_eq!(out_ascii, exact_ascii);

        let exact_two_byte = "é".repeat(MAX_DISCORD_TEXT_BYTES / 2);
        let out_two_byte = sanitize_discord_text(&exact_two_byte).unwrap();
        assert_eq!(out_two_byte.len(), MAX_DISCORD_TEXT_BYTES);
        assert_eq!(out_two_byte, exact_two_byte);
    }

    #[test]
    fn sanitize_truncates_multibyte_utf8_safely_within_128_bytes() {
        let cases = [
            "a".repeat(200),
            "é".repeat(80),
            "日本語の長い楽曲タイトル".repeat(12),
            "🎧".repeat(40),
            format!("{}日本語", "x".repeat(124)),
            format!("{}🔥🎶", "y".repeat(123)),
        ];

        for input in cases {
            let clamped = sanitize_discord_text(&input).expect("non-empty input should clamp");
            assert!(
                clamped.len() <= MAX_DISCORD_TEXT_BYTES,
                "clamped length {} exceeded {} bytes",
                clamped.len(),
                MAX_DISCORD_TEXT_BYTES
            );
            assert!(clamped.chars().count() >= MIN_DISCORD_TEXT_CHARS);
            assert!(clamped.ends_with(ELLIPSIS));
        }
    }

    // -----------------------------------------------------------------------
    // URL safety filtering & sized_thumb tests
    // -----------------------------------------------------------------------

    #[test]
    fn sized_thumb_rejects_file_and_unsafe_urls() {
        assert_eq!(
            sized_thumb("file:///home/user/.cache/ytmusic/covers/cover.jpg", 512),
            None
        );
        assert_eq!(sized_thumb("file://C:/Users/demo/cover.png", 512), None);
        assert_eq!(sized_thumb("/home/user/cover.jpg", 512), None);
        assert_eq!(
            sized_thumb("http://lh3.googleusercontent.com/abc=w60-h60-l90-rj", 512),
            None
        );
        assert_eq!(sized_thumb("data:image/png;base64,AAAA", 512), None);
        assert_eq!(sized_thumb("javascript:alert(1)", 512), None);
        assert_eq!(
            sized_thumb("https://user:pass@example.com/art.jpg", 512),
            None
        );
        assert_eq!(sized_thumb("https://127.0.0.1/art.jpg", 512), None);
        assert_eq!(sized_thumb("https://localhost/art.jpg", 512), None);
        assert_eq!(sized_thumb("", 512), None);
        assert_eq!(sized_thumb("not a url", 512), None);
    }

    #[test]
    fn sized_thumb_accepts_and_resizes_https_urls() {
        assert_eq!(
            sized_thumb(
                "https://lh3.googleusercontent.com/sampleArtwork123=w60-h60-l90-rj",
                512
            )
            .as_deref(),
            Some("https://lh3.googleusercontent.com/sampleArtwork123=w512-h512-l90-rj")
        );

        assert_eq!(
            sized_thumb(
                "https://yt3.ggpht.com/channelIcon99=s88-c-k-c0x00ffffff-no-rj",
                512
            )
            .as_deref(),
            Some("https://yt3.ggpht.com/channelIcon99=w512-h512-l90-rj")
        );

        assert_eq!(
            sized_thumb("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg", 512).as_deref(),
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")
        );

        // Oversized query string gets stripped so the HTTPS base URL still fits <= 256 bytes
        let long_query = format!(
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg?sqp={}",
            "a".repeat(300)
        );
        assert_eq!(
            sized_thumb(&long_query, 512).as_deref(),
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")
        );

        // Oversized path itself cannot fit Discord's 256-byte limit and is rejected
        let long_path = format!("https://example.com/{}.jpg", "z".repeat(300));
        assert_eq!(sized_thumb(&long_path, 512), None);
    }

    #[test]
    fn select_safe_thumbnail_skips_file_urls_and_falls_back_when_offline() {
        let mixed = vec![
            Thumbnail {
                url: "file:///tmp/highres-local-cover.jpg".to_owned(),
                width: 1000,
                height: 1000,
            },
            Thumbnail {
                url: "https://lh3.googleusercontent.com/small=w60-h60-l90-rj".to_owned(),
                width: 60,
                height: 60,
            },
            Thumbnail {
                url: "https://lh3.googleusercontent.com/large=w226-h226-l90-rj".to_owned(),
                width: 226,
                height: 226,
            },
        ];
        assert_eq!(
            select_safe_thumbnail(&mixed).as_deref(),
            Some("https://lh3.googleusercontent.com/large=w512-h512-l90-rj")
        );

        let offline_only = vec![Thumbnail {
            url: "file:///home/user/.cache/ytmusic/covers/offline.jpg".to_owned(),
            width: 512,
            height: 512,
        }];
        assert_eq!(select_safe_thumbnail(&offline_only), None);
    }

    // -----------------------------------------------------------------------
    // Activity payload, timestamps, buttons, app ID, backoff & paths
    // -----------------------------------------------------------------------

    #[test]
    fn payload_uses_listening_type_timestamps_only_when_playing_and_optional_button() {
        let track = sample_track(
            "X",
            "Artist Name",
            vec![Thumbnail {
                url: "https://lh3.googleusercontent.com/art=w120-h120-l90-rj".to_owned(),
                width: 120,
                height: 120,
            }],
        );

        let playing = PlayerSnapshot {
            track: Some(track.clone()),
            state: PlaybackState::Playing,
            position_secs: 30.0,
            duration_secs: 212.0,
            ..PlayerSnapshot::default()
        };
        let payload = PresencePayload::from_snapshot_at(&playing, true, 1_700_000_100.0)
            .expect("playing track should build payload");
        assert!(payload.details.chars().count() >= MIN_DISCORD_TEXT_CHARS);
        assert_eq!(payload.timestamps, Some((1_700_000_070, 1_700_000_282)));
        assert_eq!(
            payload.button_url.as_deref(),
            Some("https://music.youtube.com/watch?v=dQw4w9WgXcQ")
        );

        let wire = serde_json::to_value(payload.to_activity()).expect("activity should serialize");
        assert_eq!(wire["type"], 2); // ActivityType::Listening
        assert_eq!(wire["timestamps"]["start"], 1_700_000_070);
        assert_eq!(wire["timestamps"]["end"], 1_700_000_282);
        assert_eq!(
            wire["assets"]["large_image"],
            "https://lh3.googleusercontent.com/art=w512-h512-l90-rj"
        );
        assert_eq!(wire["buttons"][0]["label"], WATCH_BUTTON_LABEL);
        assert_eq!(
            wire["buttons"][0]["url"],
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        );

        assert_eq!(wire["status_display_type"], 1);
        assert_eq!(wire["details_url"], wire["buttons"][0]["url"]);
        assert_eq!(wire["assets"]["small_text"], "Playing");

        // Paused clears timestamps so Discord never shows a drifting timer
        let paused = PlayerSnapshot {
            state: PlaybackState::Paused,
            ..playing.clone()
        };
        let paused_payload = PresencePayload::from_snapshot_at(&paused, false, 1_700_000_100.0)
            .expect("paused track should still show track metadata");
        assert_eq!(paused_payload.timestamps, None);
        assert_eq!(paused_payload.button_url, None);
        let paused_wire = serde_json::to_value(paused_payload.to_activity()).unwrap();
        assert!(paused_wire.get("timestamps").is_none());
        assert!(paused_wire.get("buttons").is_none());
        assert_eq!(paused_wire["assets"]["small_text"], "Paused");

        // Zero duration clears timestamps even when Playing
        let zero_dur = PlayerSnapshot {
            duration_secs: 0.0,
            ..playing.clone()
        };
        let zero_payload = PresencePayload::from_snapshot_at(&zero_dur, false, 1_700_000_100.0)
            .expect("zero-duration track should build payload without timestamps");
        assert_eq!(zero_payload.timestamps, None);

        // Stopped or missing track clears presence completely
        let stopped = PlayerSnapshot {
            state: PlaybackState::Stopped,
            ..playing
        };
        assert_eq!(
            PresencePayload::from_snapshot_at(&stopped, true, 1_700_000_100.0),
            None
        );
        assert_eq!(
            PresencePayload::from_snapshot_at(&PlayerSnapshot::default(), true, 1_700_000_100.0),
            None
        );
    }

    #[test]
    fn names_lead_to_their_pages() {
        let link = |text: &str, id: &str| Link {
            text: text.to_owned(),
            browse: Some(BrowseTarget {
                id: id.to_owned(),
                params: None,
                kind: None,
            }),
        };
        let mut track = sample_track("Nightcall", "Kavinsky", Vec::new());
        track.artists = vec![link("Kavinsky", "UCartist")];
        track.album = Some(link("OutRun", "MPREb_album"));
        let snapshot = PlayerSnapshot {
            track: Some(track),
            state: PlaybackState::Playing,
            ..PlayerSnapshot::default()
        };
        let payload = PresencePayload::from_snapshot(&snapshot, false).unwrap();
        let wire = serde_json::to_value(payload.to_activity()).unwrap();
        assert_eq!(
            wire["state_url"],
            "https://music.youtube.com/channel/UCartist"
        );
        assert_eq!(
            wire["assets"]["large_url"],
            "https://music.youtube.com/browse/MPREb_album"
        );
        assert_eq!(wire["assets"]["large_text"], "OutRun");
        // Without a sleeve it is the logo
        assert_eq!(
            wire["assets"]["large_image"],
            format!("{PICTURES}/logo.png")
        );
        assert_eq!(page_url("channel", Some("no/id")), None);
    }

    #[test]
    fn payload_equivalence_ignores_small_tick_jitter_but_detects_seeks() {
        let track = sample_track("Song Title", "Artist", vec![]);
        let snap = PlayerSnapshot {
            track: Some(track),
            state: PlaybackState::Playing,
            position_secs: 10.0,
            duration_secs: 200.0,
            ..PlayerSnapshot::default()
        };
        let a = PresencePayload::from_snapshot_at(&snap, true, 1_700_000_100.0).unwrap();
        let b = PresencePayload::from_snapshot_at(
            &PlayerSnapshot {
                position_secs: 11.0,
                ..snap.clone()
            },
            true,
            1_700_000_101.0,
        )
        .unwrap();
        assert!(a.is_equivalent(&b));

        let seeked = PresencePayload::from_snapshot_at(
            &PlayerSnapshot {
                position_secs: 60.0,
                ..snap
            },
            true,
            1_700_000_102.0,
        )
        .unwrap();
        assert!(!a.is_equivalent(&seeked));
    }

    #[test]
    fn watch_button_url_validates_video_ids() {
        assert_eq!(
            watch_button_url("dQw4w9WgXcQ").as_deref(),
            Some("https://music.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(watch_button_url(""), None);
        assert_eq!(watch_button_url("../bad?x=1"), None);
        assert_eq!(watch_button_url("id with spaces"), None);
    }

    #[test]
    fn app_id_resolution_and_backoff_schedule() {
        assert_eq!(
            resolve_app_id_with(Some("123456"), |_| Some("999999".to_owned())),
            "123456"
        );
        assert_eq!(
            resolve_app_id_with(Some("   "), |_| Some("999999".to_owned())),
            "999999"
        );
        assert_eq!(
            resolve_app_id_with(None, |_| Some("  888888  ".to_owned())),
            "888888"
        );
        assert_eq!(resolve_app_id_with(None, |_| None), DEFAULT_DISCORD_APP_ID);

        assert_eq!(reconnect_backoff(0), Duration::from_secs(5));
        assert_eq!(reconnect_backoff(1), Duration::from_secs(15));
        assert_eq!(reconnect_backoff(2), Duration::from_secs(30));
        assert_eq!(reconnect_backoff(10), Duration::from_secs(30));
    }

    #[cfg(unix)]
    #[test]
    fn unix_ipc_candidates_cover_standard_and_flatpak_paths() {
        use std::path::PathBuf;

        let dirs = unix_ipc::candidate_dirs_with(|key| match key {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_owned()),
            _ => None,
        });

        assert!(dirs.contains(&PathBuf::from("/run/user/1000")));
        assert!(dirs.contains(&PathBuf::from("/run/user/1000/app/com.discordapp.Discord")));
        assert!(dirs.contains(&PathBuf::from("/app/com.discordapp.Discord")));
        assert!(dirs.contains(&PathBuf::from("/tmp")));
    }

    fn playing(title: &str) -> PlayerSnapshot {
        PlayerSnapshot {
            track: Some(sample_track(title, "Test Artist", vec![])),
            state: PlaybackState::Playing,
            position_secs: 5.0,
            duration_secs: 180.0,
            ..PlayerSnapshot::default()
        }
    }

    #[cfg(unix)]
    mod with_a_stand_in {
        use super::*;
        use std::io::{Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::path::{Path, PathBuf};
        use tokio::sync::mpsc::UnboundedReceiver;

        fn within_seconds<T>(mut look: impl FnMut() -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(found) = look() {
                    return found;
                }
                assert!(Instant::now() < end, "it did not come");
                thread::sleep(Duration::from_millis(5));
            }
        }

        fn next_error(events: &mut UnboundedReceiver<IntegrationEvent>) -> Option<String> {
            match within_seconds(|| events.try_recv().ok()) {
                IntegrationEvent::DiscordChanged(why) => why,
                other => panic!("{other:?}"),
            }
        }

        fn read_frame(from: &mut impl Read) -> (u32, serde_json::Value) {
            let mut number = [0u8; 4];
            from.read_exact(&mut number).expect("read opcode");
            let op = u32::from_le_bytes(number);
            from.read_exact(&mut number).expect("read length");
            let mut body = vec![0u8; u32::from_le_bytes(number) as usize];
            from.read_exact(&mut body).expect("read body");
            (op, serde_json::from_slice(&body).expect("parse json"))
        }

        fn shake_hands(with: &mut (impl Read + Write)) {
            let (op, hello) = read_frame(with);
            assert_eq!(op, 0);
            assert_eq!(hello["v"], 1);
            assert_eq!(hello["client_id"], DEFAULT_DISCORD_APP_ID);

            let ready = serde_json::json!({ "evt": "READY", "data": {} }).to_string();
            let mut reply = 1u32.to_le_bytes().to_vec();
            reply.extend_from_slice(&(ready.len() as u32).to_le_bytes());
            reply.extend_from_slice(ready.as_bytes());
            with.write_all(&reply).expect("write handshake reply");
        }

        /// Stands in for Discord.
        struct StandIn {
            listener: UnixListener,
            path: PathBuf,
        }

        impl StandIn {
            fn new(name: &str) -> Self {
                let name = format!("ytmusic-{name}-{}.sock", std::process::id());
                let path = std::env::temp_dir().join(name);
                let _ = std::fs::remove_file(&path);
                let listener = UnixListener::bind(&path).expect("bind the socket");
                listener.set_nonblocking(true).expect("look for callers");
                Self { listener, path }
            }

            fn accept(&self) -> UnixStream {
                let (mut caller, _) = within_seconds(|| self.listener.accept().ok());
                caller.set_nonblocking(false).expect("wait for frames");
                let patience = Some(Duration::from_secs(3));
                caller.set_read_timeout(patience).expect("not for ever");
                shake_hands(&mut caller);
                caller
            }
        }

        impl Drop for StandIn {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.path);
            }
        }

        fn presence_at(path: &Path) -> (DiscordPresence, UnboundedReceiver<IntegrationEvent>) {
            let (events, heard) = unbounded_channel();
            let sockets = [path.to_owned()];
            let connect = move || {
                unix_ipc::UnixFallbackIpc::connect_any(DEFAULT_DISCORD_APP_ID, &sockets)
                    .map(RpcClient::UnixFallback)
            };
            let again = Duration::from_millis(50);
            let id = DEFAULT_DISCORD_APP_ID.to_owned();
            (DiscordPresence::start(id, connect, events, again), heard)
        }

        #[test]
        fn a_song_is_shown_again_after_discord_restarts() {
            let discord = StandIn::new("restart");
            let (presence, mut events) = presence_at(&discord.path);
            presence.update(&playing("Test Song"), true, true);
            let mut caller = discord.accept();
            let (op, sent) = read_frame(&mut caller);
            assert_eq!(op, 1);
            assert_eq!(sent["cmd"], "SET_ACTIVITY");
            assert_eq!(sent["args"]["activity"]["type"], 2);
            assert_eq!(sent["args"]["activity"]["details"], "Test Song");

            drop(caller);
            assert!(next_error(&mut events).is_some());

            // Long before the five seconds until the next try are over
            presence.try_again();
            let (_, sent) = read_frame(&mut discord.accept());
            assert_eq!(sent["args"]["activity"]["details"], "Test Song");
            assert_eq!(next_error(&mut events), None);
        }

        #[test]
        fn an_error_is_over_once_nothing_is_shown() {
            let nowhere = std::env::temp_dir().join("ytmusic-no-discord.sock");
            let (presence, mut events) = presence_at(&nowhere);
            presence.update(&playing("Test Song"), true, true);
            assert!(next_error(&mut events).is_some());
            presence.update(&PlayerSnapshot::default(), true, true);
            assert_eq!(next_error(&mut events), None);
        }
    }

    #[test]
    fn a_pause_is_not_shown_longer_for_a_changed_setting() {
        let (events, _) = unbounded_channel();
        let nowhere = || Err(String::new());
        let presence = DiscordPresence::start(String::new(), nowhere, events, SEND_AGAIN_AFTER);
        let until = || presence.shared.0.lock().expect("no panic").until;
        let mut now = playing("Test Song");
        now.state = PlaybackState::Paused;

        presence.update(&now, true, true);
        let first = until();
        assert!(first.is_some());
        presence.update(&now, true, false);
        assert_eq!(until(), first);
        now.state = PlaybackState::Playing;
        presence.update(&now, true, false);
        assert_eq!(until(), None);
    }

    #[test]
    fn worker_lifecycle_update_and_idempotent_shutdown() {
        let (events, _) = unbounded_channel();
        let presence = DiscordPresence::new(None, events);
        assert_eq!(presence.app_id(), DEFAULT_DISCORD_APP_ID);

        let snap = PlayerSnapshot::default();
        presence.update(&snap, false, true);
        presence.shutdown();
        presence.shutdown();
        assert!(!presence.is_connected());
    }
}

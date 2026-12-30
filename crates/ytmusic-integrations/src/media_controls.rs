//! Cross-platform OS media controls bridge.
//!
//! Exposes playback metadata, transport controls, and timeline state to:
//! - Linux and BSD desktops via MPRIS2 over D-Bus (`zbus` backend)
//! - Windows System Media Transport Controls (SMTC)
//! - macOS `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter`

use crate::types::IntegrationEvent;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use std::ffi::c_void;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use ytmusic_core::{PlaybackState, PlayerSnapshot, Track};

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
use std::sync::Arc;
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
use std::sync::atomic::{AtomicBool, Ordering};

const DBUS_NAME: &str = "ytmusic";
const DISPLAY_NAME: &str = "YTMusic";

/// Minimum drift (in seconds) between actual playback position and predicted
/// wall-clock progress before publishing a position update to the OS.
const POSITION_DRIFT_THRESHOLD_SECS: f64 = 1.5;

/// Default relative seek distance for discrete FastForward/Rewind media buttons.
const DEFAULT_SEEK_STEP_SECS: f64 = 10.0;

/// Upper bound for duration/position conversions (1 year) so `Duration::from_secs_f64`
/// and MPRIS microsecond `i64` conversions can never overflow or panic.
const MAX_MEDIA_SECS: f64 = 365.0 * 24.0 * 60.0 * 60.0;

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
const VOLUME_SYNC_EPSILON: f64 = 0.005;

#[derive(Debug, Clone, PartialEq, Eq)]
struct MetadataState {
    track_id: String,
    title: String,
    artist: String,
    album: Option<String>,
    cover_url: Option<String>,
    duration_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackKind {
    Stopped,
    Paused,
    Playing,
}

#[derive(Debug, Clone, Copy)]
struct PlaybackSyncState {
    kind: PlaybackKind,
    position_secs: f64,
    synced_at: Instant,
}

/// Bridge between OS media session controls and the application event loop.
#[derive(Debug)]
pub struct MediaControlsBridge {
    controls: MediaControls,
    last_metadata: Option<MetadataState>,
    last_playback: Option<PlaybackSyncState>,
    active: bool,
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    last_volume: Option<f64>,
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    volume_dirty: Arc<AtomicBool>,
}

impl MediaControlsBridge {
    /// Creates and attaches OS media controls without a platform window handle.
    ///
    /// On Linux/BSD this registers an MPRIS2 service on the user D-Bus session bus.
    /// On macOS this hooks `MPNowPlayingInfoCenter` / `MPRemoteCommandCenter`.
    /// On Windows, SMTC requires a valid `HWND`; call [`Self::with_hwnd`] once the
    /// main window exists, otherwise this returns `Err` gracefully without panicking.
    pub fn new(tx: UnboundedSender<IntegrationEvent>) -> Result<Self, String> {
        Self::with_hwnd(tx, None)
    }

    /// Creates and attaches OS media controls with an optional Win32 `HWND`.
    ///
    /// Returns `Err(reason)` gracefully if the OS media session (such as D-Bus on
    /// headless Linux or missing `HWND` on Windows) is unavailable.
    pub fn with_hwnd(
        tx: UnboundedSender<IntegrationEvent>,
        hwnd: Option<*mut c_void>,
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        let hwnd = match hwnd {
            Some(ptr) if !ptr.is_null() => Some(ptr),
            _ => {
                return Err(
                    "Windows media controls (SMTC) require a non-null window handle (HWND)"
                        .to_string(),
                );
            }
        };

        #[cfg(not(target_os = "windows"))]
        let hwnd = {
            let _ = hwnd;
            None
        };

        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        check_dbus_session_available()?;

        let config = PlatformConfig {
            dbus_name: DBUS_NAME,
            display_name: DISPLAY_NAME,
            hwnd,
        };

        let mut controls = MediaControls::new(config)
            .map_err(|err| format!("failed to create OS media controls: {err}"))?;

        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        let volume_dirty = Arc::new(AtomicBool::new(false));
        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        let volume_dirty_cb = Arc::clone(&volume_dirty);

        controls
            .attach(move |event: MediaControlEvent| {
                #[cfg(all(
                    unix,
                    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
                ))]
                if matches!(event, MediaControlEvent::SetVolume(_)) {
                    volume_dirty_cb.store(true, Ordering::Release);
                }

                if let Some(mapped) = map_control_event(event) {
                    let _ = tx.send(mapped);
                }
            })
            .map_err(|err| format!("failed to attach OS media controls: {err}"))?;

        Ok(Self {
            controls,
            last_metadata: None,
            last_playback: None,
            active: true,
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            last_volume: None,
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            volume_dirty,
        })
    }

    /// Returns `true` while the underlying OS media controls handle remains active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Detaches the media controls from the OS session early.
    pub fn detach(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Err(err) = self.controls.detach() {
            tracing::debug!("failed to detach OS media controls cleanly: {err}");
        }
    }

    /// Synchronizes track metadata, playback status, position, and (on MPRIS) volume
    /// from the latest player snapshot.
    ///
    /// Deduplicates metadata and playback updates to avoid unnecessary D-Bus / OS IPC
    /// traffic during normal playback ticks.
    pub fn update(&mut self, snapshot: &PlayerSnapshot) {
        if !self.active {
            return;
        }

        let metadata_changed = self.sync_metadata(snapshot);
        if !self.active {
            return;
        }

        self.sync_playback(snapshot, Instant::now(), metadata_changed);
        if !self.active {
            return;
        }

        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        self.sync_volume(snapshot);
    }

    fn sync_metadata(&mut self, snapshot: &PlayerSnapshot) -> bool {
        let Some(track) = snapshot.track.as_ref() else {
            if self.last_metadata.is_none() {
                return false;
            }
            if let Err(err) = self.controls.set_metadata(MediaMetadata::default()) {
                self.handle_backend_error("clear metadata", &err);
            }
            self.last_metadata = None;
            return true;
        };

        let (next_state, exact_duration) = build_metadata_state(track, snapshot.duration_secs);
        if self.last_metadata.as_ref() == Some(&next_state) {
            return false;
        }

        let metadata = MediaMetadata {
            title: (!next_state.title.is_empty()).then_some(next_state.title.as_str()),
            album: next_state.album.as_deref(),
            artist: (!next_state.artist.is_empty()).then_some(next_state.artist.as_str()),
            cover_url: next_state.cover_url.as_deref(),
            duration: exact_duration,
        };

        if let Err(err) = self.controls.set_metadata(metadata) {
            if is_fatal_backend_error(&err) {
                self.handle_backend_error("set metadata", &err);
                return false;
            }

            if next_state.cover_url.is_some() {
                tracing::warn!(
                    "OS media controls rejected metadata with cover art ({err}); retrying without cover"
                );
                let fallback_metadata = MediaMetadata {
                    title: (!next_state.title.is_empty()).then_some(next_state.title.as_str()),
                    album: next_state.album.as_deref(),
                    artist: (!next_state.artist.is_empty()).then_some(next_state.artist.as_str()),
                    cover_url: None,
                    duration: exact_duration,
                };
                if let Err(retry_err) = self.controls.set_metadata(fallback_metadata) {
                    self.handle_backend_error("set metadata (fallback)", &retry_err);
                }
            } else {
                self.handle_backend_error("set metadata", &err);
            }
        }

        self.last_metadata = Some(next_state);
        true
    }

    fn sync_playback(&mut self, snapshot: &PlayerSnapshot, now: Instant, metadata_changed: bool) {
        let kind = playback_kind_for(snapshot);
        let pos_secs = sanitize_media_secs(snapshot.position_secs);

        if !should_update_playback(
            self.last_playback.as_ref(),
            kind,
            pos_secs,
            now,
            metadata_changed,
        ) {
            return;
        }

        let playback = match kind {
            PlaybackKind::Stopped => MediaPlayback::Stopped,
            PlaybackKind::Paused => MediaPlayback::Paused {
                progress: Some(MediaPosition(Duration::from_secs_f64(pos_secs))),
            },
            PlaybackKind::Playing => MediaPlayback::Playing {
                progress: Some(MediaPosition(Duration::from_secs_f64(pos_secs))),
            },
        };

        if let Err(err) = self.controls.set_playback(playback) {
            self.handle_backend_error("set playback", &err);
            return;
        }

        self.last_playback = Some(PlaybackSyncState {
            kind,
            position_secs: pos_secs,
            synced_at: now,
        });
    }

    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    fn sync_volume(&mut self, snapshot: &PlayerSnapshot) {
        let volume = if snapshot.muted || !snapshot.volume.is_finite() {
            0.0
        } else {
            f64::from(snapshot.volume).clamp(0.0, 1.0)
        };

        let forced = self.volume_dirty.swap(false, Ordering::AcqRel);
        let changed = self
            .last_volume
            .is_none_or(|prev| (prev - volume).abs() > VOLUME_SYNC_EPSILON);

        if !forced && !changed {
            return;
        }

        if let Err(err) = self.controls.set_volume(volume) {
            self.handle_backend_error("set volume", &err);
            return;
        }

        self.last_volume = Some(volume);
    }

    fn handle_backend_error(&mut self, action: &str, err: &souvlaki::Error) {
        if is_fatal_backend_error(err) {
            tracing::warn!(
                "OS media controls session disconnected during {action}: {err}; disabling bridge"
            );
            self.active = false;
        } else {
            tracing::warn!("OS media controls {action} failed: {err}");
        }
    }
}

fn is_fatal_backend_error(err: &souvlaki::Error) -> bool {
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        matches!(
            err,
            souvlaki::Error::ThreadPanicked | souvlaki::Error::ThreadNotRunning
        )
    }
    #[cfg(not(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    )))]
    {
        let _ = err;
        false
    }
}

fn map_control_event(event: MediaControlEvent) -> Option<IntegrationEvent> {
    match event {
        MediaControlEvent::Play => Some(IntegrationEvent::Play),
        MediaControlEvent::Pause => Some(IntegrationEvent::Pause),
        MediaControlEvent::Toggle => Some(IntegrationEvent::TogglePlayPause),
        MediaControlEvent::Stop => Some(IntegrationEvent::Stop),
        MediaControlEvent::Next => Some(IntegrationEvent::Next),
        MediaControlEvent::Previous => Some(IntegrationEvent::Previous),
        MediaControlEvent::SetPosition(MediaPosition(pos)) => {
            Some(IntegrationEvent::SeekTo(pos.as_secs_f64()))
        }
        MediaControlEvent::SeekBy(direction, delta) => {
            let secs = delta.as_secs_f64();
            let signed = match direction {
                SeekDirection::Forward => secs,
                SeekDirection::Backward => -secs,
            };
            Some(IntegrationEvent::SeekBy(signed))
        }
        MediaControlEvent::Seek(direction) => {
            let signed = match direction {
                SeekDirection::Forward => DEFAULT_SEEK_STEP_SECS,
                SeekDirection::Backward => -DEFAULT_SEEK_STEP_SECS,
            };
            Some(IntegrationEvent::SeekBy(signed))
        }
        MediaControlEvent::SetVolume(vol) => {
            if vol.is_nan() {
                None
            } else {
                Some(IntegrationEvent::SetVolume(vol.clamp(0.0, 1.0) as f32))
            }
        }
        MediaControlEvent::Raise => Some(IntegrationEvent::ShowMainWindow),
        MediaControlEvent::Quit => Some(IntegrationEvent::QuitApp),
        MediaControlEvent::SetShuffle(_) | MediaControlEvent::OpenUri(_) => None,
        _ => None,
    }
}

fn build_metadata_state(
    track: &Track,
    snapshot_duration_secs: f64,
) -> (MetadataState, Option<Duration>) {
    let title = track.title.trim().to_string();

    let artist = {
        let primary = track.author.trim();
        if !primary.is_empty() {
            primary.to_string()
        } else {
            track
                .artists
                .iter()
                .map(|link| link.text.trim())
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        }
    };

    let album = track
        .album
        .as_ref()
        .map(|link| link.text.trim().to_string())
        .filter(|name| !name.is_empty());

    let cover_url = resolve_cover_url(track);

    let exact_duration = if track.is_live {
        None
    } else if snapshot_duration_secs.is_finite() && snapshot_duration_secs > 0.0 {
        Some(Duration::from_secs_f64(
            snapshot_duration_secs.min(MAX_MEDIA_SECS),
        ))
    } else if track.duration_seconds > 0 {
        Some(Duration::from_secs(
            u64::from(track.duration_seconds).min(MAX_MEDIA_SECS as u64),
        ))
    } else {
        None
    };

    let state = MetadataState {
        track_id: track.id.clone(),
        title,
        artist,
        album,
        cover_url,
        duration_secs: exact_duration.map(|d| d.as_secs()),
    };

    (state, exact_duration)
}

/// Resolves cover artwork URL for OS media overlays.
///
/// Prefers an on-disk `local_cover_path` converted to a percent-encoded `file://` URL
/// via [`url::Url::from_file_path`], falling back to the largest valid HTTPS thumbnail.
fn resolve_cover_url(track: &Track) -> Option<String> {
    if let Some(raw_local) = track.local_cover_path.as_deref().map(str::trim)
        && !raw_local.is_empty()
    {
        let path = Path::new(raw_local);
        if path.is_file() {
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::fs::canonicalize(path).unwrap_or_else(|_| {
                    std::env::current_dir()
                        .map(|cwd| cwd.join(path))
                        .unwrap_or_else(|_| path.to_path_buf())
                })
            };

            if let Ok(file_url) = url::Url::from_file_path(&absolute) {
                return Some(file_url.into());
            }
        }
    }

    track
        .thumbnails
        .iter()
        .filter_map(|thumb| {
            let normalized = normalize_https_url(&thumb.url)?;
            let area = u64::from(thumb.width) * u64::from(thumb.height);
            let max_dim = thumb.width.max(thumb.height);
            Some(((area, max_dim), normalized))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, url)| url)
}

fn normalize_https_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate = if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };

    let parsed = url::Url::parse(&candidate).ok()?;
    if parsed.scheme() == "https" && parsed.has_host() {
        Some(candidate)
    } else {
        None
    }
}

fn playback_kind_for(snapshot: &PlayerSnapshot) -> PlaybackKind {
    if snapshot.track.is_none() {
        return PlaybackKind::Stopped;
    }

    match snapshot.state {
        PlaybackState::Playing => PlaybackKind::Playing,
        PlaybackState::Paused | PlaybackState::Loading | PlaybackState::Buffering => {
            PlaybackKind::Paused
        }
        PlaybackState::Stopped => PlaybackKind::Stopped,
    }
}

fn sanitize_media_secs(secs: f64) -> f64 {
    if !secs.is_finite() || secs <= 0.0 {
        0.0
    } else {
        secs.min(MAX_MEDIA_SECS)
    }
}

fn should_update_playback(
    last: Option<&PlaybackSyncState>,
    kind: PlaybackKind,
    pos_secs: f64,
    now: Instant,
    metadata_changed: bool,
) -> bool {
    if metadata_changed {
        return true;
    }

    let Some(prev) = last else {
        return true;
    };

    if prev.kind != kind {
        return true;
    }

    match kind {
        PlaybackKind::Stopped => false,
        PlaybackKind::Playing => {
            let elapsed = now.saturating_duration_since(prev.synced_at).as_secs_f64();
            let predicted = prev.position_secs + elapsed;
            (pos_secs - predicted).abs() > POSITION_DRIFT_THRESHOLD_SECS
        }
        PlaybackKind::Paused => {
            (pos_secs - prev.position_secs).abs() > POSITION_DRIFT_THRESHOLD_SECS
        }
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn check_dbus_session_available() -> Result<(), String> {
    let env_addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let fallback_socket = default_dbus_session_socket_path();
    check_dbus_session_address(env_addr.as_deref(), fallback_socket.as_deref())
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn default_dbus_session_socket_path() -> Option<std::path::PathBuf> {
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = runtime_dir.trim();
        if !trimmed.is_empty() {
            return Some(std::path::PathBuf::from(trimmed).join("bus"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata("/proc/self") {
            return Some(std::path::PathBuf::from(format!(
                "/run/user/{}/bus",
                meta.uid()
            )));
        }
    }

    None
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn check_dbus_session_address(
    env_addr: Option<&str>,
    fallback_socket: Option<&Path>,
) -> Result<(), String> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::net::UnixStream;

    match env_addr {
        Some(raw) => {
            let addr = raw.trim();
            if addr.is_empty() {
                return Err("DBUS_SESSION_BUS_ADDRESS is empty".to_string());
            }

            let Some((transport, params)) = addr.split_once(':') else {
                return Err(format!("invalid DBUS_SESSION_BUS_ADDRESS: {addr}"));
            };

            if transport == "unix" {
                for pair in params.split(',') {
                    if let Some(encoded_path) = pair.strip_prefix("path=") {
                        let path_bytes = percent_decode_dbus_bytes(encoded_path);
                        let path = std::path::PathBuf::from(OsString::from_vec(path_bytes));
                        UnixStream::connect(&path).map_err(|err| {
                            format!(
                                "D-Bus session socket unavailable at {}: {err}",
                                path.display()
                            )
                        })?;
                        return Ok(());
                    }

                    #[cfg(target_os = "linux")]
                    if let Some(encoded_name) = pair.strip_prefix("abstract=") {
                        use std::os::linux::net::SocketAddrExt;
                        use std::os::unix::net::SocketAddr;

                        let name_bytes = percent_decode_dbus_bytes(encoded_name);
                        let sock_addr =
                            SocketAddr::from_abstract_name(&name_bytes).map_err(|err| {
                                format!("invalid abstract D-Bus socket address: {err}")
                            })?;
                        UnixStream::connect_addr(&sock_addr).map_err(|err| {
                            format!("abstract D-Bus session socket unavailable: {err}")
                        })?;
                        return Ok(());
                    }
                }
            }

            Ok(())
        }
        None => {
            let bus_path = fallback_socket.ok_or_else(|| {
                "D-Bus session bus unavailable (DBUS_SESSION_BUS_ADDRESS and XDG_RUNTIME_DIR unset)"
                    .to_string()
            })?;
            UnixStream::connect(bus_path).map_err(|err| {
                format!(
                    "D-Bus session bus unavailable at {}: {err}",
                    bus_path.display()
                )
            })?;
            Ok(())
        }
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn percent_decode_dbus_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }

    out
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{LikeStatus, Link, Thumbnail, VideoType};

    fn sample_track() -> Track {
        Track {
            id: "vid123".to_string(),
            title: "Midnight Drive".to_string(),
            author: "Synth Artist".to_string(),
            artists: vec![Link {
                text: "Synth Artist".to_string(),
                browse: None,
            }],
            album: Some(Link {
                text: "Neon Nights".to_string(),
                browse: None,
            }),
            channel_id: None,
            duration_seconds: 210,
            thumbnails: vec![
                Thumbnail {
                    url: "http://insecure.example.com/huge.jpg".to_string(),
                    width: 2000,
                    height: 2000,
                },
                Thumbnail {
                    url: "https://cdn.example.com/small.jpg".to_string(),
                    width: 120,
                    height: 120,
                },
                Thumbnail {
                    url: "https://cdn.example.com/large.jpg".to_string(),
                    width: 544,
                    height: 544,
                },
            ],
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    #[test]
    fn maps_all_transport_and_app_events() {
        assert!(matches!(
            map_control_event(MediaControlEvent::Play),
            Some(IntegrationEvent::Play)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Pause),
            Some(IntegrationEvent::Pause)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Toggle),
            Some(IntegrationEvent::TogglePlayPause)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Stop),
            Some(IntegrationEvent::Stop)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Next),
            Some(IntegrationEvent::Next)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Previous),
            Some(IntegrationEvent::Previous)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Raise),
            Some(IntegrationEvent::ShowMainWindow)
        ));
        assert!(matches!(
            map_control_event(MediaControlEvent::Quit),
            Some(IntegrationEvent::QuitApp)
        ));
    }

    #[test]
    fn maps_position_and_signed_seek_events() {
        match map_control_event(MediaControlEvent::SetPosition(MediaPosition(
            Duration::from_millis(42_500),
        ))) {
            Some(IntegrationEvent::SeekTo(secs)) => assert!((secs - 42.5).abs() < 1e-6),
            other => panic!("unexpected mapping: {other:?}"),
        }

        match map_control_event(MediaControlEvent::SeekBy(
            SeekDirection::Forward,
            Duration::from_secs(15),
        )) {
            Some(IntegrationEvent::SeekBy(secs)) => assert!((secs - 15.0).abs() < 1e-6),
            other => panic!("unexpected mapping: {other:?}"),
        }

        match map_control_event(MediaControlEvent::SeekBy(
            SeekDirection::Backward,
            Duration::from_millis(7_500),
        )) {
            Some(IntegrationEvent::SeekBy(secs)) => assert!((secs + 7.5).abs() < 1e-6),
            other => panic!("unexpected mapping: {other:?}"),
        }

        match map_control_event(MediaControlEvent::Seek(SeekDirection::Backward)) {
            Some(IntegrationEvent::SeekBy(secs)) => {
                assert!((secs + DEFAULT_SEEK_STEP_SECS).abs() < 1e-6)
            }
            other => panic!("unexpected mapping: {other:?}"),
        }
    }

    #[test]
    fn clamps_volume_and_rejects_nan() {
        match map_control_event(MediaControlEvent::SetVolume(2.5)) {
            Some(IntegrationEvent::SetVolume(v)) => assert_eq!(v, 1.0),
            other => panic!("unexpected mapping: {other:?}"),
        }
        match map_control_event(MediaControlEvent::SetVolume(-0.4)) {
            Some(IntegrationEvent::SetVolume(v)) => assert_eq!(v, 0.0),
            other => panic!("unexpected mapping: {other:?}"),
        }
        match map_control_event(MediaControlEvent::SetVolume(0.65)) {
            Some(IntegrationEvent::SetVolume(v)) => assert!((v - 0.65).abs() < 1e-6),
            other => panic!("unexpected mapping: {other:?}"),
        }
        match map_control_event(MediaControlEvent::SetVolume(f64::INFINITY)) {
            Some(IntegrationEvent::SetVolume(v)) => assert_eq!(v, 1.0),
            other => panic!("unexpected mapping: {other:?}"),
        }
        match map_control_event(MediaControlEvent::SetVolume(f64::NEG_INFINITY)) {
            Some(IntegrationEvent::SetVolume(v)) => assert_eq!(v, 0.0),
            other => panic!("unexpected mapping: {other:?}"),
        }
        assert!(map_control_event(MediaControlEvent::SetVolume(f64::NAN)).is_none());
    }

    #[test]
    fn resolves_local_cover_file_url_with_percent_encoding() {
        let dir = std::env::temp_dir().join(format!(
            "ytmusic-media-controls-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cover art #1 (hd).jpg");
        std::fs::write(&file, b"fake-jpeg").unwrap();

        let mut track = sample_track();
        track.local_cover_path = Some(file.to_string_lossy().into_owned());

        let resolved = resolve_cover_url(&track).expect("local cover should resolve");
        assert!(resolved.starts_with("file://"));
        assert!(resolved.contains("cover%20art%20%231"));
        assert_eq!(
            url::Url::parse(&resolved).unwrap().to_file_path().unwrap(),
            file
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_largest_https_thumbnail_when_local_missing() {
        let mut track = sample_track();
        track.local_cover_path = Some("/nonexistent/ytmusic/missing-cover.jpg".to_string());

        let resolved = resolve_cover_url(&track);
        assert_eq!(
            resolved.as_deref(),
            Some("https://cdn.example.com/large.jpg")
        );
    }

    #[test]
    fn deduplicates_playback_updates_within_wall_clock_threshold() {
        let t0 = Instant::now();
        let synced = PlaybackSyncState {
            kind: PlaybackKind::Playing,
            position_secs: 20.0,
            synced_at: t0,
        };

        // Normal wall-clock playback progression (+5.0s elapsed, +5.4s pos -> 0.4s drift)
        let t1 = t0 + Duration::from_secs(5);
        assert!(!should_update_playback(
            Some(&synced),
            PlaybackKind::Playing,
            25.4,
            t1,
            false
        ));

        // Seek jump (+5.0s elapsed, pos jumped to 30.0s -> 5.0s drift > 1.5s)
        assert!(should_update_playback(
            Some(&synced),
            PlaybackKind::Playing,
            30.0,
            t1,
            false
        ));

        // Playback state transition always updates
        assert!(should_update_playback(
            Some(&synced),
            PlaybackKind::Paused,
            25.0,
            t1,
            false
        ));

        // Metadata change always forces a playback/position refresh
        assert!(should_update_playback(
            Some(&synced),
            PlaybackKind::Playing,
            25.0,
            t1,
            true
        ));

        // Paused does not advance with wall-clock time
        let paused = PlaybackSyncState {
            kind: PlaybackKind::Paused,
            position_secs: 40.0,
            synced_at: t0,
        };
        assert!(!should_update_playback(
            Some(&paused),
            PlaybackKind::Paused,
            40.5,
            t1,
            false
        ));
        assert!(should_update_playback(
            Some(&paused),
            PlaybackKind::Paused,
            42.0,
            t1,
            false
        ));
    }

    #[test]
    fn metadata_state_detects_relevant_changes_and_handles_live_tracks() {
        let mut track = sample_track();
        let (s1, d1) = build_metadata_state(&track, 210.4);
        let (s2, _) = build_metadata_state(&track, 210.9);
        // Sub-second float jitter in duration does not cause churn
        assert_eq!(s1, s2);
        assert!(d1.is_some());

        // Live stream clears duration
        track.is_live = true;
        let (s_live, d_live) = build_metadata_state(&track, 500.0);
        assert!(d_live.is_none());
        assert_eq!(s_live.duration_secs, None);
        assert_ne!(s1, s_live);
    }

    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    #[test]
    fn dbus_session_probe_rejects_unavailable_addresses_and_accepts_live_socket() {
        assert!(check_dbus_session_address(Some(""), None).is_err());
        assert!(check_dbus_session_address(Some("not-a-bus-address"), None).is_err());
        assert!(
            check_dbus_session_address(Some("unix:path=/nonexistent/dbus/socket"), None).is_err()
        );
        assert!(check_dbus_session_address(None, None).is_err());
        assert!(
            check_dbus_session_address(None, Some(Path::new("/nonexistent/dbus/bus"))).is_err()
        );

        let dir =
            std::env::temp_dir().join(format!("ytmusic-dbus-probe-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join("test bus.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();

        let encoded = format!(
            "unix:path={},guid=deadbeef",
            sock_path.to_string_lossy().replace(' ', "%20")
        );
        assert!(check_dbus_session_address(Some(&encoded), None).is_ok());
        assert!(check_dbus_session_address(None, Some(&sock_path)).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

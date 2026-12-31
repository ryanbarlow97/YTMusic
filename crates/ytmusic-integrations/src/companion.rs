//! Optional clean-room Companion HTTP/WebSocket Remote Control API v1.
//!
//! Disabled by default. When started, exposes an Axum 0.8 HTTP + WebSocket API
//! bound to `127.0.0.1:{port}` by default (or a caller-configured interface such
//! as `0.0.0.0:{port}` for LAN remote control), with interactive 4-digit pairing,
//! HMAC-SHA256 signed bearer tokens stored in memory and optionally persisted in
//! the OS keyring, live WebSocket state broadcasts, and best-effort mDNS service
//! discovery (`_ytmusic._tcp.local.`).

use crate::types::{IntegrationEvent, PairingDecision};
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use mdns_sd::{ServiceDaemon, ServiceInfo};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{oneshot, watch};
use tower_http::cors::{Any, CorsLayer};
use ytmusic_core::{
    LikeStatus, PlaybackState, PlayerSnapshot, RepeatMode, SecretStore, Thumbnail, VideoType,
};

/// Default TCP port for the Companion API v1 server.
pub const DEFAULT_COMPANION_PORT: u16 = 9863;
/// API version identifier advertised on `/metadata` and mDNS TXT records.
pub const COMPANION_API_VERSION: &str = "v1";
/// Application display name advertised on `/metadata` and mDNS discovery.
pub const COMPANION_APP_NAME: &str = "YTMusic";
/// mDNS service type registered for LAN discovery.
pub const MDNS_SERVICE_TYPE: &str = "_ytmusic._tcp.local.";
/// Default pairing code time-to-live (30 seconds).
pub const PAIRING_CODE_TTL: Duration = Duration::from_secs(30);

const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_PENDING_PAIRINGS: usize = 16;
const VOLUME_STEP: f32 = 0.05;
const TOKEN_PREFIX: &str = "ytmc1";
const KEYRING_SIGNING_KEY: &str = "companion_signing_key";
const KEYRING_AUTHORIZED_APPS: &str = "companion_authorized_apps";
const MDNS_STOP_TIMEOUT: Duration = Duration::from_millis(200);

// ---------------------------------------------------------------------------
// Configuration & Public Data Types
// ---------------------------------------------------------------------------

/// Configuration options for starting [`CompanionServer`] / [`CompanionHandle`].
#[derive(Debug, Clone)]
pub struct CompanionConfig {
    /// Network interface address to bind. Defaults to `127.0.0.1` for security;
    /// callers enabling LAN pairing can configure `0.0.0.0` (or a specific IP).
    pub bind_addr: IpAddr,
    /// TCP port to bind (`0` lets the OS pick an ephemeral port).
    pub port: u16,
    /// Whether new pairing requests (`POST /api/v1/auth/requestcode`) are accepted.
    pub allow_pairing: bool,
    /// Whether to advertise `_ytmusic._tcp.local.` via mDNS (best-effort).
    pub advertise_mdns: bool,
    /// Whether to load/save signing key & authorized apps in the OS keyring.
    pub persist_tokens: bool,
    /// Time-to-live for 4-digit pairing codes and confirmation waits.
    pub pairing_ttl: Duration,
}

impl Default for CompanionConfig {
    fn default() -> Self {
        Self {
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: DEFAULT_COMPANION_PORT,
            allow_pairing: false,
            advertise_mdns: true,
            persist_tokens: !cfg!(test),
            pairing_ttl: PAIRING_CODE_TTL,
        }
    }
}

impl CompanionConfig {
    /// Loopback-only (`127.0.0.1:{port}`) configuration (secure default).
    pub fn local(port: u16, allow_pairing: bool) -> Self {
        Self {
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            allow_pairing,
            ..Self::default()
        }
    }

    /// All-interfaces (`0.0.0.0:{port}`) configuration for LAN remote clients.
    pub fn lan(port: u16, allow_pairing: bool) -> Self {
        Self {
            bind_addr: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            port,
            allow_pairing,
            ..Self::default()
        }
    }
}

/// Public metadata for an authorized companion client (never exposes token material).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedApp {
    pub app_id: String,
    pub app_name: String,
    pub app_version: String,
    /// UTC Unix timestamp (seconds) when authorization was granted.
    pub authorized_at: i64,
}

/// Response returned by `GET /metadata`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataResponse {
    pub api_versions: Vec<String>,
    pub name: String,
}

/// Request body for `POST /api/v1/auth/requestcode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthRequestCodePayload {
    pub app_id: String,
    pub app_name: String,
    pub app_version: String,
}

/// Response body for `POST /api/v1/auth/requestcode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthRequestCodeResponse {
    pub code: String,
}

/// Request body for `POST /api/v1/auth/request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthRequestPayload {
    pub app_id: String,
    pub code: String,
}

/// Response body for `POST /api/v1/auth/request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthTokenResponse {
    pub token: String,
}

/// Error payload returned for rejected Companion API requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionErrorResponse {
    pub error: String,
    pub message: String,
}

/// API v1 player snapshot returned by `GET /api/v1/state` and pushed over `GET /api/v1/realtime`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionStateResponse {
    pub player: CompanionPlayerState,
    pub video: Option<CompanionVideoInfo>,
    pub playlist_id: Option<String>,
}

/// Playback transport and queue snapshot nested under `player`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionPlayerState {
    /// Numeric playback status (`-1` stopped/unknown, `0` paused, `1` playing, `2` buffering/loading).
    pub track_state: i8,
    pub state: PlaybackState,
    pub video_progress: f64,
    /// Normalized volume percentage (`0..=100`).
    pub volume: u8,
    pub is_muted: bool,
    pub is_shuffled: bool,
    pub repeat_mode: RepeatMode,
    pub queue: CompanionQueueState,
}

/// Active queue state nested under `player.queue`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionQueueState {
    pub items: Vec<CompanionQueueItem>,
    pub selected_item_index: Option<usize>,
    pub repeat_mode: RepeatMode,
}

/// Single entry in the playback queue exposed over Companion API v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionQueueItem {
    pub video_id: String,
    pub title: String,
    pub author: String,
    pub duration_seconds: u32,
    pub thumbnails: Vec<Thumbnail>,
    pub selected: bool,
}

/// Current track/video metadata nested under `video`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionVideoInfo {
    pub id: String,
    pub title: String,
    pub author: String,
    pub album: Option<String>,
    pub duration_seconds: u32,
    pub thumbnails: Vec<Thumbnail>,
    pub like_status: LikeStatus,
    pub video_type: VideoType,
    pub is_live: bool,
}

impl From<&PlayerSnapshot> for CompanionStateResponse {
    fn from(snapshot: &PlayerSnapshot) -> Self {
        let track_state = match snapshot.state {
            PlaybackState::Stopped => -1,
            PlaybackState::Paused => 0,
            PlaybackState::Playing => 1,
            PlaybackState::Loading | PlaybackState::Buffering => 2,
        };

        let volume = if snapshot.volume.is_finite() {
            (snapshot.volume.clamp(0.0, 1.0) * 100.0).round() as u8
        } else {
            0
        };

        let video_progress = if snapshot.position_secs.is_finite() && snapshot.position_secs >= 0.0
        {
            snapshot.position_secs
        } else {
            0.0
        };

        let items = snapshot
            .queue
            .iter()
            .enumerate()
            .map(|(idx, item)| CompanionQueueItem {
                video_id: item.track.id.clone(),
                title: item.track.title.clone(),
                author: item.track.author.clone(),
                duration_seconds: item.track.duration_seconds,
                thumbnails: item.track.thumbnails.clone(),
                selected: snapshot.current_index == Some(idx),
            })
            .collect();

        let video = snapshot.track.as_ref().map(|track| {
            let duration_seconds = if track.duration_seconds > 0 {
                track.duration_seconds
            } else if snapshot.duration_secs.is_finite() && snapshot.duration_secs > 0.0 {
                snapshot.duration_secs.round() as u32
            } else {
                0
            };

            CompanionVideoInfo {
                id: track.id.clone(),
                title: track.title.clone(),
                author: track.author.clone(),
                album: track.album.as_ref().map(|a| a.text.clone()),
                duration_seconds,
                thumbnails: track.thumbnails.clone(),
                like_status: track.like_status,
                video_type: track.video_type,
                is_live: track.is_live,
            }
        });

        let playlist_id = snapshot
            .playlist_id
            .clone()
            .or_else(|| snapshot.track.as_ref().and_then(|t| t.playlist_id.clone()));

        Self {
            player: CompanionPlayerState {
                track_state,
                state: snapshot.state,
                video_progress,
                volume,
                is_muted: snapshot.muted,
                is_shuffled: snapshot.shuffle,
                repeat_mode: snapshot.repeat,
                queue: CompanionQueueState {
                    items,
                    selected_item_index: snapshot.current_index,
                    repeat_mode: snapshot.repeat,
                },
            },
            video,
            playlist_id,
        }
    }
}

/// Payload for [`CompanionCommand::ChangeVideo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeVideoPayload {
    pub video_id: String,
    #[serde(default)]
    pub playlist_id: Option<String>,
}

/// Strongly typed commands accepted by `POST /api/v1/command`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", content = "data", rename_all = "camelCase")]
pub enum CompanionCommand {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
    /// Target volume in `0..=100` percentage scale.
    SetVolume(f32),
    Mute,
    Unmute,
    /// Target playback position in seconds (`>= 0.0`).
    SeekTo(f64),
    /// Explicit repeat mode (`"none"` / `0`, `"all"` / `1`, `"one"` / `2`).
    RepeatMode(#[serde(deserialize_with = "deserialize_repeat_mode")] RepeatMode),
    Shuffle,
    PlayQueueIndex(usize),
    ChangeVideo(ChangeVideoPayload),
    ToggleLike,
    ToggleDislike,
}

impl CompanionCommand {
    /// Validates the command payload and maps it onto an [`IntegrationEvent`].
    ///
    /// Returns `Ok(None)` when the command is already satisfied (for example,
    /// `Mute` while already muted or `Unmute` while already unmuted).
    pub fn into_integration_event(
        self,
        currently_muted: bool,
    ) -> Result<Option<IntegrationEvent>, String> {
        match self {
            Self::PlayPause => Ok(Some(IntegrationEvent::TogglePlayPause)),
            Self::Play => Ok(Some(IntegrationEvent::Play)),
            Self::Pause => Ok(Some(IntegrationEvent::Pause)),
            Self::Next => Ok(Some(IntegrationEvent::Next)),
            Self::Previous => Ok(Some(IntegrationEvent::Previous)),
            Self::VolumeUp => Ok(Some(IntegrationEvent::VolumeDelta(VOLUME_STEP))),
            Self::VolumeDown => Ok(Some(IntegrationEvent::VolumeDelta(-VOLUME_STEP))),
            Self::SetVolume(percent) => {
                if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
                    return Err("setVolume data must be a finite number between 0 and 100".into());
                }
                Ok(Some(IntegrationEvent::SetVolume(
                    (percent / 100.0).clamp(0.0, 1.0),
                )))
            }
            Self::Mute => {
                if currently_muted {
                    Ok(None)
                } else {
                    Ok(Some(IntegrationEvent::ToggleMute))
                }
            }
            Self::Unmute => {
                if currently_muted {
                    Ok(Some(IntegrationEvent::ToggleMute))
                } else {
                    Ok(None)
                }
            }
            Self::SeekTo(seconds) => {
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err("seekTo data must be a finite non-negative number".into());
                }
                Ok(Some(IntegrationEvent::SeekTo(seconds)))
            }
            Self::RepeatMode(mode) => Ok(Some(IntegrationEvent::SetRepeat(mode))),
            Self::Shuffle => Ok(Some(IntegrationEvent::ToggleShuffle)),
            Self::PlayQueueIndex(index) => Ok(Some(IntegrationEvent::PlayQueueIndex(index))),
            Self::ChangeVideo(payload) => {
                let video_id = validate_identifier(&payload.video_id, "videoId", 64)?;
                let playlist_id = match payload.playlist_id {
                    Some(raw) => {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(validate_identifier(trimmed, "playlistId", 128)?)
                        }
                    }
                    None => None,
                };
                Ok(Some(IntegrationEvent::PlayVideo {
                    video_id,
                    playlist_id,
                }))
            }
            Self::ToggleLike => Ok(Some(IntegrationEvent::ToggleLike)),
            Self::ToggleDislike => Ok(Some(IntegrationEvent::ToggleDislike)),
        }
    }
}

fn deserialize_repeat_mode<'de, D>(deserializer: D) -> Result<RepeatMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct RepeatModeVisitor;

    impl serde::de::Visitor<'_> for RepeatModeVisitor {
        type Value = RepeatMode;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .write_str("a repeat mode string (\"none\", \"all\", \"one\") or integer (0, 1, 2)")
        }

        fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            match value.trim().to_ascii_lowercase().as_str() {
                "none" => Ok(RepeatMode::None),
                "all" => Ok(RepeatMode::All),
                "one" => Ok(RepeatMode::One),
                other => Err(E::invalid_value(serde::de::Unexpected::Str(other), &self)),
            }
        }

        fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            match value {
                0 => Ok(RepeatMode::None),
                1 => Ok(RepeatMode::All),
                2 => Ok(RepeatMode::One),
                other => Err(E::invalid_value(
                    serde::de::Unexpected::Unsigned(other),
                    &self,
                )),
            }
        }

        fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            match value {
                0 => Ok(RepeatMode::None),
                1 => Ok(RepeatMode::All),
                2 => Ok(RepeatMode::One),
                other => Err(E::invalid_value(
                    serde::de::Unexpected::Signed(other),
                    &self,
                )),
            }
        }
    }

    deserializer.deserialize_any(RepeatModeVisitor)
}

// ---------------------------------------------------------------------------
// Internal Server State, Persistence & Cryptography
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuthorizedAppRecord {
    app: AuthorizedApp,
    token_hash: String,
}

struct PendingPairing {
    app_id: String,
    app_name: String,
    app_version: String,
    expires_at: Instant,
    claimed: bool,
    decision_tx: watch::Sender<Option<PairingDecision>>,
}

struct CompanionSharedState {
    allow_pairing: AtomicBool,
    persist_tokens: bool,
    pairing_ttl: Duration,
    signing_key: [u8; 32],
    pending_pairings: Mutex<HashMap<String, PendingPairing>>,
    authorized_apps: Mutex<HashMap<String, AuthorizedAppRecord>>,
    snapshot_rx: watch::Receiver<PlayerSnapshot>,
    event_tx: UnboundedSender<IntegrationEvent>,
    shutdown_rx: watch::Receiver<bool>,
    revocation_tx: watch::Sender<u64>,
}

impl CompanionSharedState {
    fn new(
        config: &CompanionConfig,
        snapshot_rx: watch::Receiver<PlayerSnapshot>,
        event_tx: UnboundedSender<IntegrationEvent>,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Self {
        let (signing_key, loaded_apps) = load_persisted_credentials(config.persist_tokens);
        let (revocation_tx, _) = watch::channel(0u64);

        Self {
            allow_pairing: AtomicBool::new(config.allow_pairing),
            persist_tokens: config.persist_tokens,
            pairing_ttl: config.pairing_ttl,
            signing_key,
            pending_pairings: Mutex::new(HashMap::new()),
            authorized_apps: Mutex::new(loaded_apps),
            snapshot_rx,
            event_tx,
            shutdown_rx,
            revocation_tx,
        }
    }

    fn is_allow_pairing(&self) -> bool {
        self.allow_pairing.load(Ordering::SeqCst)
    }

    fn set_allow_pairing(&self, allow: bool) {
        self.allow_pairing.store(allow, Ordering::SeqCst);
        if !allow {
            self.cancel_all_pending_pairings();
        }
    }

    fn cancel_all_pending_pairings(&self) {
        let mut pending = lock_unpoisoned(&self.pending_pairings);
        for entry in pending.values() {
            if entry.decision_tx.borrow().is_none() {
                entry.decision_tx.send_replace(Some(PairingDecision::Deny));
            }
        }
        pending.clear();
    }

    fn respond_pairing(&self, code: &str, decision: PairingDecision) {
        let now = Instant::now();
        let mut pending = lock_unpoisoned(&self.pending_pairings);
        prune_expired_pairings(&mut pending, now);

        if let Some(entry) = pending.get(code.trim())
            && entry.decision_tx.borrow().is_none()
        {
            entry.decision_tx.send_replace(Some(decision));
        }
    }

    fn issue_token(&self, app_id: String, app_name: String, app_version: String) -> String {
        let token = generate_signed_token(&self.signing_key, &app_id);
        let token_hash = sha256_hex(token.as_bytes());
        let record = AuthorizedAppRecord {
            app: AuthorizedApp {
                app_id: app_id.clone(),
                app_name,
                app_version,
                authorized_at: Utc::now().timestamp(),
            },
            token_hash,
        };

        let snapshot = {
            let mut apps = lock_unpoisoned(&self.authorized_apps);
            let replaced = apps.insert(app_id, record).is_some();
            if replaced {
                self.bump_revocation_epoch();
            }
            apps.values().cloned().collect::<Vec<_>>()
        };

        if self.persist_tokens {
            save_persisted_apps(&snapshot);
        }

        token
    }

    fn verify_bearer_token(&self, token: &str) -> Option<(String, String)> {
        let (nonce, provided_sig) = parse_signed_token(token)?;
        let candidate_hash = sha256_hex(token.as_bytes());

        let matched_app_id = {
            let apps = lock_unpoisoned(&self.authorized_apps);
            let mut found = None;
            for record in apps.values() {
                if ct_eq(record.token_hash.as_bytes(), candidate_hash.as_bytes()) {
                    found = Some(record.app.app_id.clone());
                }
            }
            found
        }?;

        let expected_sig = sign_token_payload(&self.signing_key, &matched_app_id, &nonce);
        if ct_eq(&provided_sig, &expected_sig) {
            Some((matched_app_id, candidate_hash))
        } else {
            None
        }
    }

    fn is_token_hash_still_valid(&self, app_id: &str, token_hash: &str) -> bool {
        let apps = lock_unpoisoned(&self.authorized_apps);
        apps.get(app_id)
            .is_some_and(|record| ct_eq(record.token_hash.as_bytes(), token_hash.as_bytes()))
    }

    fn revoke_token(&self, app_id: &str) {
        let (removed, snapshot) = {
            let mut apps = lock_unpoisoned(&self.authorized_apps);
            let removed = apps.remove(app_id).is_some();
            let snapshot = if removed {
                Some(apps.values().cloned().collect::<Vec<_>>())
            } else {
                None
            };
            (removed, snapshot)
        };

        if removed {
            self.bump_revocation_epoch();
            if self.persist_tokens
                && let Some(records) = snapshot
            {
                save_persisted_apps(&records);
            }
        }
    }

    fn list_authorized_apps(&self) -> Vec<AuthorizedApp> {
        let apps = lock_unpoisoned(&self.authorized_apps);
        let mut list: Vec<AuthorizedApp> = apps.values().map(|r| r.app.clone()).collect();
        list.sort_by(|a, b| {
            b.authorized_at
                .cmp(&a.authorized_at)
                .then_with(|| a.app_id.cmp(&b.app_id))
        });
        list
    }

    fn bump_revocation_epoch(&self) {
        self.revocation_tx.send_modify(|epoch| {
            *epoch = epoch.wrapping_add(1);
        });
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn prune_expired_pairings(pending: &mut HashMap<String, PendingPairing>, now: Instant) {
    pending.retain(|_, entry| entry.expires_at > now);
}

fn load_persisted_credentials(
    persist_tokens: bool,
) -> ([u8; 32], HashMap<String, AuthorizedAppRecord>) {
    if !persist_tokens {
        return (generate_random_bytes(), HashMap::new());
    }

    let persisted_key = SecretStore::get(KEYRING_SIGNING_KEY)
        .and_then(|raw| hex::decode(raw.trim()).ok())
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());

    let Some(signing_key) = persisted_key else {
        let fresh_key = generate_random_bytes();
        if let Err(err) = SecretStore::set(KEYRING_SIGNING_KEY, &hex::encode(fresh_key)) {
            tracing::warn!(error = %err, "could not persist companion signing key in keyring");
        }
        return (fresh_key, HashMap::new());
    };

    let apps = match SecretStore::get(KEYRING_AUTHORIZED_APPS) {
        Some(raw) => match serde_json::from_str::<Vec<AuthorizedAppRecord>>(&raw) {
            Ok(records) => records
                .into_iter()
                .map(|r| (r.app.app_id.clone(), r))
                .collect(),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "ignoring corrupted companion authorized apps payload in keyring"
                );
                HashMap::new()
            }
        },
        None => HashMap::new(),
    };

    (signing_key, apps)
}

fn save_persisted_apps(records: &[AuthorizedAppRecord]) {
    match serde_json::to_string(records) {
        Ok(encoded) => {
            if let Err(err) = SecretStore::set(KEYRING_AUTHORIZED_APPS, &encoded) {
                tracing::warn!(error = %err, "could not persist companion authorized apps in keyring");
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not serialize companion authorized apps");
        }
    }
}

fn generate_random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    rand::rng().fill(&mut buf);
    buf
}

fn generate_signed_token(signing_key: &[u8; 32], app_id: &str) -> String {
    let nonce: [u8; 32] = generate_random_bytes();
    let signature = sign_token_payload(signing_key, app_id, &nonce);
    format!(
        "{TOKEN_PREFIX}.{}.{}",
        hex::encode(nonce),
        hex::encode(signature)
    )
}

fn parse_signed_token(token: &str) -> Option<([u8; 32], [u8; 32])> {
    let mut parts = token.split('.');
    let prefix = parts.next()?;
    let nonce_hex = parts.next()?;
    let sig_hex = parts.next()?;
    if parts.next().is_some() || prefix != TOKEN_PREFIX {
        return None;
    }

    let nonce_bytes = hex::decode(nonce_hex).ok()?;
    let sig_bytes = hex::decode(sig_hex).ok()?;
    let nonce = <[u8; 32]>::try_from(nonce_bytes).ok()?;
    let sig = <[u8; 32]>::try_from(sig_bytes).ok()?;
    Some((nonce, sig))
}

fn sign_token_payload(signing_key: &[u8; 32], app_id: &str, nonce: &[u8; 32]) -> [u8; 32] {
    let mut message = Vec::with_capacity(24 + app_id.len() + nonce.len());
    message.extend_from_slice(b"ytmusic-companion-v1:");
    message.extend_from_slice(app_id.as_bytes());
    message.push(b':');
    message.extend_from_slice(nonce);
    hmac_sha256(signing_key, &message)
}

/// RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;

    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// Input Validation Helpers
// ---------------------------------------------------------------------------

fn validate_identifier(raw: &str, field: &str, max_len: usize) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return Err(format!(
            "{field} must be between 1 and {max_len} characters"
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "{field} may only contain ASCII letters, digits, '-', '_', or '.'"
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_display_text(raw: &str, field: &str, max_len: usize) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_len {
        return Err(format!(
            "{field} must be between 1 and {max_len} characters"
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!("{field} must not contain control characters"));
    }
    Ok(trimmed.to_string())
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let mut parts = value.split_whitespace();
    let scheme = parts.next()?;
    let token = parts.next()?;
    if parts.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return None;
    }
    Some(token)
}

// ---------------------------------------------------------------------------
// Safe Optional mDNS Service Advertising
// ---------------------------------------------------------------------------

struct MdnsRegistration {
    daemon: ServiceDaemon,
    fullname: String,
}

impl MdnsRegistration {
    fn start(local_addr: SocketAddr) -> Option<Self> {
        let daemon = match ServiceDaemon::new() {
            Ok(daemon) => daemon,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "companion mDNS daemon failed to initialize; continuing without mDNS discovery"
                );
                return None;
            }
        };

        let host_label = resolved_host_label();
        let host_name = format!("{host_label}.local.");
        let instance_name = if host_label == "ytmusic" {
            COMPANION_APP_NAME.to_string()
        } else {
            format!("{COMPANION_APP_NAME}-{host_label}")
        };
        let properties = [
            ("version", COMPANION_API_VERSION),
            ("api", "/api/v1"),
            ("name", COMPANION_APP_NAME),
        ];

        let info_result = if local_addr.ip().is_unspecified() {
            ServiceInfo::new(
                MDNS_SERVICE_TYPE,
                &instance_name,
                &host_name,
                "",
                local_addr.port(),
                &properties[..],
            )
            .map(ServiceInfo::enable_addr_auto)
        } else {
            ServiceInfo::new(
                MDNS_SERVICE_TYPE,
                &instance_name,
                &host_name,
                local_addr.ip().to_string(),
                local_addr.port(),
                &properties[..],
            )
        };

        let service_info = match info_result {
            Ok(info) => info,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "failed to build companion mDNS service record; continuing without mDNS discovery"
                );
                let _ = daemon.shutdown();
                return None;
            }
        };

        let fullname = service_info.get_fullname().to_string();
        if let Err(err) = daemon.register(service_info) {
            tracing::warn!(
                error = %err,
                service = %fullname,
                "failed to register companion mDNS service; continuing without mDNS discovery"
            );
            let _ = daemon.shutdown();
            return None;
        }

        tracing::info!(
            service = %fullname,
            port = local_addr.port(),
            "registered companion mDNS service"
        );

        Some(Self { daemon, fullname })
    }

    fn stop(self) {
        match self.daemon.unregister(&self.fullname) {
            Ok(rx) => {
                let _ = rx.recv_timeout(MDNS_STOP_TIMEOUT);
            }
            Err(err) => {
                tracing::debug!(
                    error = %err,
                    service = %self.fullname,
                    "failed to unregister companion mDNS service"
                );
            }
        }
        match self.daemon.shutdown() {
            Ok(rx) => {
                let _ = rx.recv_timeout(MDNS_STOP_TIMEOUT);
            }
            Err(err) => {
                tracing::debug!(error = %err, "failed to shut down companion mDNS daemon");
            }
        }
    }
}

fn resolved_host_label() -> String {
    let raw = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default();

    let sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(48)
        .collect();

    let trimmed = sanitized.trim_matches('-');
    if trimmed.is_empty() {
        "ytmusic".to_string()
    } else {
        trimmed.to_string()
    }
}

// ---------------------------------------------------------------------------
// Axum 0.8 HTTP + WebSocket Server & Handle
// ---------------------------------------------------------------------------

/// Entry point for constructing and starting the Companion API v1 HTTP + WebSocket server.
pub struct CompanionServer;

impl CompanionServer {
    /// Starts the Companion server on `127.0.0.1:{port}` with default secure settings.
    pub fn start(
        port: u16,
        allow_pairing: bool,
        snapshot_rx: watch::Receiver<PlayerSnapshot>,
        event_tx: UnboundedSender<IntegrationEvent>,
    ) -> Result<CompanionHandle, String> {
        CompanionHandle::start(port, allow_pairing, snapshot_rx, event_tx)
    }

    /// Starts the Companion server with explicit [`CompanionConfig`] (such as `0.0.0.0` bind).
    pub fn start_with_config(
        config: CompanionConfig,
        snapshot_rx: watch::Receiver<PlayerSnapshot>,
        event_tx: UnboundedSender<IntegrationEvent>,
    ) -> Result<CompanionHandle, String> {
        CompanionHandle::start_with_config(config, snapshot_rx, event_tx)
    }

    fn build_router(state: Arc<CompanionSharedState>) -> Router {
        let cors = CorsLayer::new()
            .allow_origin(Any)
            .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);

        Router::new()
            .route("/metadata", get(handle_metadata))
            .route("/api/v1/auth/requestcode", post(handle_auth_request_code))
            .route("/api/v1/auth/request", post(handle_auth_request))
            .route("/api/v1/state", get(handle_state))
            .route("/api/v1/command", post(handle_command))
            .route("/api/v1/realtime", get(handle_realtime))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(cors)
            .with_state(state)
    }
}

enum ServerRunner {
    TokioTask(tokio::task::JoinHandle<()>),
    BackgroundThread(std::thread::JoinHandle<()>),
}

/// Live handle to a running Companion HTTP/WebSocket server and optional mDNS registration.
///
/// Calling [`CompanionHandle::stop`] (or dropping the handle) triggers graceful shutdown via
/// `tokio::sync::oneshot`, closes active WebSockets immediately, releases the TCP port, and
/// unregisters any mDNS advertisement.
pub struct CompanionHandle {
    local_addr: SocketAddr,
    state: Arc<CompanionSharedState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    shutdown_watch: watch::Sender<bool>,
    mdns: Option<MdnsRegistration>,
    runner: Option<ServerRunner>,
}

impl CompanionHandle {
    /// Starts the Companion HTTP/WebSocket server on `127.0.0.1:{port}` (secure loopback default).
    ///
    /// To bind a non-loopback address (for example `0.0.0.0:{port}` for LAN remote control),
    /// use [`CompanionHandle::start_with_config`] with [`CompanionConfig::lan`].
    pub fn start(
        port: u16,
        allow_pairing: bool,
        snapshot_rx: watch::Receiver<PlayerSnapshot>,
        event_tx: UnboundedSender<IntegrationEvent>,
    ) -> Result<Self, String> {
        Self::start_with_config(
            CompanionConfig::local(port, allow_pairing),
            snapshot_rx,
            event_tx,
        )
    }

    /// Starts the Companion HTTP/WebSocket server with custom [`CompanionConfig`].
    pub fn start_with_config(
        config: CompanionConfig,
        snapshot_rx: watch::Receiver<PlayerSnapshot>,
        event_tx: UnboundedSender<IntegrationEvent>,
    ) -> Result<Self, String> {
        let std_listener =
            std::net::TcpListener::bind(SocketAddr::new(config.bind_addr, config.port)).map_err(
                |err| {
                    format!(
                        "failed to bind companion server on {}:{}: {err}",
                        config.bind_addr, config.port
                    )
                },
            )?;
        std_listener
            .set_nonblocking(true)
            .map_err(|err| format!("failed to configure companion listener: {err}"))?;
        let local_addr = std_listener
            .local_addr()
            .map_err(|err| format!("failed to inspect bound companion address: {err}"))?;

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let (shutdown_watch, shutdown_watch_rx) = watch::channel(false);

        let state = Arc::new(CompanionSharedState::new(
            &config,
            snapshot_rx,
            event_tx,
            shutdown_watch_rx,
        ));
        let router = CompanionServer::build_router(Arc::clone(&state));

        let runner = if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            let listener = tokio::net::TcpListener::from_std(std_listener)
                .map_err(|err| format!("failed to adopt companion TCP listener: {err}"))?;
            let task = rt_handle.spawn(run_axum_server(listener, router, shutdown_rx, local_addr));
            ServerRunner::TokioTask(task)
        } else {
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
            let thread_handle = std::thread::Builder::new()
                .name("ytmusic-companion".into())
                .spawn(move || {
                    let rt = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(err) => {
                            let _ = ready_tx.send(Err(format!(
                                "failed to create companion Tokio runtime: {err}"
                            )));
                            return;
                        }
                    };

                    rt.block_on(async move {
                        let listener = match tokio::net::TcpListener::from_std(std_listener) {
                            Ok(listener) => {
                                let _ = ready_tx.send(Ok(()));
                                listener
                            }
                            Err(err) => {
                                let _ = ready_tx.send(Err(format!(
                                    "failed to adopt companion TCP listener: {err}"
                                )));
                                return;
                            }
                        };

                        run_axum_server(listener, router, shutdown_rx, local_addr).await;
                    });
                })
                .map_err(|err| format!("failed to spawn companion server thread: {err}"))?;

            match ready_rx.recv() {
                Ok(Ok(())) => ServerRunner::BackgroundThread(thread_handle),
                Ok(Err(err)) => {
                    let _ = thread_handle.join();
                    return Err(err);
                }
                Err(_) => {
                    let _ = thread_handle.join();
                    return Err("companion server thread exited before ready".into());
                }
            }
        };

        let mdns = if config.advertise_mdns {
            MdnsRegistration::start(local_addr)
        } else {
            None
        };

        tracing::info!(
            addr = %local_addr,
            allow_pairing = config.allow_pairing,
            mdns = mdns.is_some(),
            "companion server started"
        );

        Ok(Self {
            local_addr,
            state,
            shutdown_tx: Some(shutdown_tx),
            shutdown_watch,
            mdns,
            runner: Some(runner),
        })
    }

    /// Returns the actual bound socket address (useful when started with port `0`).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Returns the actual bound TCP port.
    pub fn port(&self) -> u16 {
        self.local_addr.port()
    }

    /// Returns whether new pairing requests are currently permitted.
    pub fn allow_pairing(&self) -> bool {
        self.state.is_allow_pairing()
    }

    /// Enables or disables new pairing requests dynamically.
    ///
    /// Disabling pairing immediately denies any in-flight undecided pairing prompts.
    pub fn set_allow_pairing(&self, allow: bool) {
        self.state.set_allow_pairing(allow);
    }

    /// Delivers the user's [`PairingDecision`] for a pending 4-digit pairing code.
    pub fn respond_pairing(&self, code: &str, decision: PairingDecision) {
        self.state.respond_pairing(code, decision);
    }

    /// Revokes the bearer token for `app_id`, disconnecting any active WebSockets for that token.
    pub fn revoke_token(&self, app_id: &str) {
        self.state.revoke_token(app_id);
    }

    /// Lists all currently authorized companion apps (without exposing secrets).
    pub fn list_authorized_apps(&self) -> Vec<AuthorizedApp> {
        self.state.list_authorized_apps()
    }

    /// Returns `true` if `_ytmusic._tcp.local.` mDNS advertising is active.
    pub fn mdns_registered(&self) -> bool {
        self.mdns.is_some()
    }

    /// Gracefully stops the HTTP/WebSocket server and unregisters mDNS immediately.
    pub fn stop(mut self) {
        self.trigger_shutdown();
        if let Some(ServerRunner::BackgroundThread(thread_handle)) = self.runner.take() {
            let _ = thread_handle.join();
        }
    }

    /// Async variant of [`CompanionHandle::stop`] that awaits complete server task exit
    /// (guaranteeing the TCP listener socket is fully dropped before returning).
    pub async fn stop_async(mut self) {
        self.trigger_shutdown();
        match self.runner.take() {
            Some(ServerRunner::TokioTask(task)) => {
                let _ = task.await;
            }
            Some(ServerRunner::BackgroundThread(thread_handle)) => {
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = thread_handle.join();
                })
                .await;
            }
            None => {}
        }
    }

    fn trigger_shutdown(&mut self) {
        self.state.cancel_all_pending_pairings();
        self.shutdown_watch.send_replace(true);
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(mdns) = self.mdns.take() {
            mdns.stop();
        }
    }
}

impl Drop for CompanionHandle {
    fn drop(&mut self) {
        self.trigger_shutdown();
    }
}

async fn run_axum_server(
    listener: tokio::net::TcpListener,
    router: Router,
    shutdown_rx: oneshot::Receiver<()>,
    local_addr: SocketAddr,
) {
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = shutdown_rx.await;
    });

    if let Err(err) = server.await {
        tracing::warn!(addr = %local_addr, error = %err, "companion server exited with error");
    } else {
        tracing::info!(addr = %local_addr, "companion server stopped cleanly");
    }
}

// ---------------------------------------------------------------------------
// Route Handlers
// ---------------------------------------------------------------------------

fn json_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(CompanionErrorResponse {
            error: code.to_string(),
            message: message.into(),
        }),
    )
        .into_response()
}

fn unauthorized_response(message: &str) -> Response {
    let mut response = json_error(StatusCode::UNAUTHORIZED, "unauthorized", message);
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"YTMusic Companion API v1\""),
    );
    response
}

async fn handle_metadata() -> Json<MetadataResponse> {
    Json(MetadataResponse {
        api_versions: vec![COMPANION_API_VERSION.to_string()],
        name: COMPANION_APP_NAME.to_string(),
    })
}

async fn handle_auth_request_code(
    State(state): State<Arc<CompanionSharedState>>,
    payload: Result<Json<AuthRequestCodePayload>, JsonRejection>,
) -> Response {
    let Json(payload) = match payload {
        Ok(json) => json,
        Err(err) => {
            return json_error(StatusCode::BAD_REQUEST, "invalid_payload", err.body_text());
        }
    };

    let app_id = match validate_identifier(&payload.app_id, "appId", 64) {
        Ok(v) => v,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_app_id", msg),
    };
    let app_name = match validate_display_text(&payload.app_name, "appName", 64) {
        Ok(v) => v,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_app_name", msg),
    };
    let app_version = match validate_display_text(&payload.app_version, "appVersion", 32) {
        Ok(v) => v,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_app_version", msg),
    };

    if !state.is_allow_pairing() {
        return json_error(
            StatusCode::FORBIDDEN,
            "pairing_disabled",
            "Companion pairing is currently disabled",
        );
    }

    let now = Instant::now();
    let code = {
        let mut pending = lock_unpoisoned(&state.pending_pairings);
        prune_expired_pairings(&mut pending, now);

        if pending.len() >= MAX_PENDING_PAIRINGS {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_pending_requests",
                "Too many pending pairing requests; please try again shortly",
            );
        }

        let mut rng = rand::rng();
        let mut generated = None;
        for _ in 0..32 {
            let candidate = format!("{:04}", rng.random_range(0u32..10_000));
            if !pending.contains_key(&candidate) {
                generated = Some(candidate);
                break;
            }
        }

        let Some(code) = generated else {
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "code_generation_failed",
                "Could not allocate a unique pairing code",
            );
        };

        let (decision_tx, _decision_rx) = watch::channel(None);
        pending.insert(
            code.clone(),
            PendingPairing {
                app_id: app_id.clone(),
                app_name: app_name.clone(),
                app_version: app_version.clone(),
                expires_at: now + state.pairing_ttl,
                claimed: false,
                decision_tx,
            },
        );
        code
    };

    if state
        .event_tx
        .send(IntegrationEvent::CompanionAuthRequested {
            app_id,
            app_name,
            app_version,
            code: code.clone(),
        })
        .is_err()
    {
        lock_unpoisoned(&state.pending_pairings).remove(&code);
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "app_unavailable",
            "Application event loop is not available to confirm pairing",
        );
    }

    (StatusCode::OK, Json(AuthRequestCodeResponse { code })).into_response()
}

struct PendingCodeGuard {
    state: Arc<CompanionSharedState>,
    code: String,
}

impl Drop for PendingCodeGuard {
    fn drop(&mut self) {
        lock_unpoisoned(&self.state.pending_pairings).remove(&self.code);
    }
}

async fn handle_auth_request(
    State(state): State<Arc<CompanionSharedState>>,
    payload: Result<Json<AuthRequestPayload>, JsonRejection>,
) -> Response {
    let Json(payload) = match payload {
        Ok(json) => json,
        Err(err) => {
            return json_error(StatusCode::BAD_REQUEST, "invalid_payload", err.body_text());
        }
    };

    let app_id = match validate_identifier(&payload.app_id, "appId", 64) {
        Ok(v) => v,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_app_id", msg),
    };
    let code = payload.code.trim().to_string();
    if code.len() != 4 || !code.chars().all(|c| c.is_ascii_digit()) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_code",
            "code must be a 4-digit pairing code",
        );
    }

    if !state.is_allow_pairing() {
        return json_error(
            StatusCode::FORBIDDEN,
            "pairing_disabled",
            "Companion pairing is currently disabled",
        );
    }

    let now = Instant::now();
    let (app_name, app_version, remaining, mut decision_rx) = {
        let mut pending = lock_unpoisoned(&state.pending_pairings);
        prune_expired_pairings(&mut pending, now);

        let Some(entry) = pending.get_mut(&code) else {
            return json_error(
                StatusCode::FORBIDDEN,
                "invalid_or_expired_code",
                "Pairing code is invalid or has expired",
            );
        };

        if entry.app_id != app_id {
            return json_error(
                StatusCode::FORBIDDEN,
                "app_id_mismatch",
                "Pairing code does not match the requesting appId",
            );
        }

        if entry.claimed {
            return json_error(
                StatusCode::FORBIDDEN,
                "code_already_in_use",
                "Pairing code is already being processed",
            );
        }

        let remaining = entry.expires_at.saturating_duration_since(now);
        if remaining.is_zero() {
            pending.remove(&code);
            return json_error(
                StatusCode::REQUEST_TIMEOUT,
                "pairing_timeout",
                "Pairing code expired before confirmation",
            );
        }

        entry.claimed = true;
        (
            entry.app_name.clone(),
            entry.app_version.clone(),
            remaining,
            entry.decision_tx.subscribe(),
        )
    };

    // Ensure the code is single-use even if the client disconnects mid-wait.
    let _cleanup_guard = PendingCodeGuard {
        state: Arc::clone(&state),
        code,
    };

    let mut shutdown_rx = state.shutdown_rx.clone();
    let decision = if let Some(existing) = *decision_rx.borrow() {
        Ok(existing)
    } else {
        let wait_decision = async {
            match decision_rx.wait_for(|d| d.is_some()).await {
                Ok(guard) => guard.ok_or(StatusCode::FORBIDDEN),
                Err(_) => Err(StatusCode::FORBIDDEN),
            }
        };

        tokio::select! {
            res = tokio::time::timeout(remaining, wait_decision) => {
                match res {
                    Ok(inner) => inner,
                    Err(_) => Err(StatusCode::REQUEST_TIMEOUT),
                }
            }
            _ = shutdown_rx.wait_for(|stopped| *stopped) => {
                Err(StatusCode::FORBIDDEN)
            }
        }
    };

    match decision {
        Ok(PairingDecision::Allow) => {
            let token = state.issue_token(app_id, app_name, app_version);
            (StatusCode::OK, Json(AuthTokenResponse { token })).into_response()
        }
        Ok(PairingDecision::Deny) => json_error(
            StatusCode::FORBIDDEN,
            "pairing_denied",
            "Pairing request was denied by the user",
        ),
        Err(StatusCode::REQUEST_TIMEOUT) => json_error(
            StatusCode::REQUEST_TIMEOUT,
            "pairing_timeout",
            "Pairing request timed out waiting for user confirmation",
        ),
        Err(_) => json_error(
            StatusCode::FORBIDDEN,
            "pairing_cancelled",
            "Pairing request was cancelled",
        ),
    }
}

async fn handle_state(
    State(state): State<Arc<CompanionSharedState>>,
    headers: HeaderMap,
) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        return unauthorized_response("Missing or malformed Bearer token");
    };
    if state.verify_bearer_token(token).is_none() {
        return unauthorized_response("Invalid or revoked Bearer token");
    }

    let response = {
        let snapshot = state.snapshot_rx.borrow();
        CompanionStateResponse::from(&*snapshot)
    };
    (StatusCode::OK, Json(response)).into_response()
}

async fn handle_command(
    State(state): State<Arc<CompanionSharedState>>,
    headers: HeaderMap,
    payload: Result<Json<CompanionCommand>, JsonRejection>,
) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        return unauthorized_response("Missing or malformed Bearer token");
    };
    if state.verify_bearer_token(token).is_none() {
        return unauthorized_response("Invalid or revoked Bearer token");
    }

    let Json(command) = match payload {
        Ok(json) => json,
        Err(err) => {
            return json_error(StatusCode::BAD_REQUEST, "invalid_command", err.body_text());
        }
    };

    let currently_muted = state.snapshot_rx.borrow().muted;
    let event = match command.into_integration_event(currently_muted) {
        Ok(Some(event)) => event,
        Ok(None) => return StatusCode::NO_CONTENT.into_response(),
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_command_data", msg),
    };

    if state.event_tx.send(event).is_err() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "player_unavailable",
            "Application event loop is not available",
        );
    }

    StatusCode::NO_CONTENT.into_response()
}

#[derive(Debug, Default, Deserialize)]
struct RealtimeQuery {
    token: Option<String>,
}

async fn handle_realtime(
    State(state): State<Arc<CompanionSharedState>>,
    headers: HeaderMap,
    Query(query): Query<RealtimeQuery>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let candidate = extract_bearer_token(&headers).or_else(|| {
        query
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    });

    let Some(token) = candidate else {
        return unauthorized_response(
            "Missing Bearer token in Authorization header or ?token query",
        );
    };

    let Some((app_id, token_hash)) = state.verify_bearer_token(token) else {
        return unauthorized_response("Invalid or revoked Bearer token");
    };

    let ws = match ws {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };

    ws.on_upgrade(move |socket| run_realtime_socket(socket, state, app_id, token_hash))
}

async fn run_realtime_socket(
    mut socket: WebSocket,
    state: Arc<CompanionSharedState>,
    app_id: String,
    token_hash: String,
) {
    let mut snapshot_rx = state.snapshot_rx.clone();
    let mut shutdown_rx = state.shutdown_rx.clone();
    let mut revocation_rx = state.revocation_tx.subscribe();

    // Push the initial state immediately upon upgrade.
    let initial_payload = {
        let snapshot = snapshot_rx.borrow_and_update();
        serde_json::to_string(&CompanionStateResponse::from(&*snapshot))
    };

    match initial_payload {
        Ok(text) => {
            if socket.send(Message::Text(text.into())).await.is_err() {
                return;
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to serialize initial companion snapshot");
            return;
        }
    }

    loop {
        tokio::select! {
            changed = snapshot_rx.changed() => {
                if changed.is_err() {
                    let _ = socket.send(Message::Close(Some(CloseFrame {
                        code: close_code::AWAY,
                        reason: "player state channel closed".into(),
                    }))).await;
                    break;
                }
                let serialized = {
                    let snapshot = snapshot_rx.borrow_and_update();
                    serde_json::to_string(&CompanionStateResponse::from(&*snapshot))
                };
                match serialized {
                    Ok(text) => {
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to serialize companion snapshot");
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(_)))
                    | Some(Ok(Message::Pong(_)))
                    | Some(Ok(Message::Text(_)))
                    | Some(Ok(Message::Binary(_))) => {}
                    Some(Err(_)) => break,
                }
            }
            revoked = revocation_rx.changed() => {
                if revoked.is_err() || !state.is_token_hash_still_valid(&app_id, &token_hash) {
                    let _ = socket.send(Message::Close(Some(CloseFrame {
                        code: close_code::POLICY,
                        reason: "token revoked".into(),
                    }))).await;
                    break;
                }
            }
            shutdown = shutdown_rx.changed() => {
                if shutdown.is_err() || *shutdown_rx.borrow() {
                    let _ = socket.send(Message::Close(Some(CloseFrame {
                        code: close_code::AWAY,
                        reason: "server shutting down".into(),
                    }))).await;
                    break;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Focused Unit & Integration Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::mpsc;
    use ytmusic_core::{Link, QueueItem, Track};

    fn test_config(allow_pairing: bool) -> CompanionConfig {
        CompanionConfig {
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            allow_pairing,
            advertise_mdns: false,
            persist_tokens: false,
            pairing_ttl: Duration::from_secs(5),
        }
    }

    fn sample_snapshot() -> PlayerSnapshot {
        let track = Track {
            id: "dQw4w9WgXcQ".into(),
            title: "Sample Track".into(),
            author: "Sample Artist".into(),
            artists: vec![Link {
                text: "Sample Artist".into(),
                browse: None,
            }],
            album: Some(Link {
                text: "Sample Album".into(),
                browse: None,
            }),
            channel_id: Some("UC123".into()),
            duration_seconds: 213,
            thumbnails: vec![Thumbnail {
                url: "https://example.invalid/thumb.jpg".into(),
                width: 544,
                height: 544,
            }],
            like_status: LikeStatus::Like,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: Some("/secret/local/path.opus".into()),
            local_cover_path: Some("/secret/local/cover.jpg".into()),
            playlist_id: Some("PL_SAMPLE".into()),
        };

        PlayerSnapshot {
            track: Some(track.clone()),
            playlist_id: Some("PL_SAMPLE".into()),
            state: PlaybackState::Playing,
            position_secs: 42.5,
            duration_secs: 213.0,
            volume: 0.75,
            muted: false,
            shuffle: true,
            repeat: RepeatMode::All,
            queue: vec![QueueItem {
                track,
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }],
            current_index: Some(0),
            is_local: false,
            stream_codec: Some("opus".into()),
            stream_bitrate_kbps: Some(160),
            stream_video_quality: None,
            video_sizes: Vec::new(),
        }
    }

    #[test]
    fn hmac_sha256_matches_rfc4231_vector() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn deserialize_every_companion_command_and_preserve_repeat_modes() {
        let cases: Vec<(&str, CompanionCommand)> = vec![
            (r#"{"command":"playPause"}"#, CompanionCommand::PlayPause),
            (
                r#"{"command":"playPause","data":null}"#,
                CompanionCommand::PlayPause,
            ),
            (r#"{"command":"play"}"#, CompanionCommand::Play),
            (r#"{"command":"pause"}"#, CompanionCommand::Pause),
            (r#"{"command":"next"}"#, CompanionCommand::Next),
            (r#"{"command":"previous"}"#, CompanionCommand::Previous),
            (r#"{"command":"volumeUp"}"#, CompanionCommand::VolumeUp),
            (r#"{"command":"volumeDown"}"#, CompanionCommand::VolumeDown),
            (
                r#"{"command":"setVolume","data":65}"#,
                CompanionCommand::SetVolume(65.0),
            ),
            (r#"{"command":"mute"}"#, CompanionCommand::Mute),
            (r#"{"command":"unmute"}"#, CompanionCommand::Unmute),
            (
                r#"{"command":"seekTo","data":91.25}"#,
                CompanionCommand::SeekTo(91.25),
            ),
            // RepeatMode string forms — all 3 variants must stay distinct
            (
                r#"{"command":"repeatMode","data":"none"}"#,
                CompanionCommand::RepeatMode(RepeatMode::None),
            ),
            (
                r#"{"command":"repeatMode","data":"all"}"#,
                CompanionCommand::RepeatMode(RepeatMode::All),
            ),
            (
                r#"{"command":"repeatMode","data":"one"}"#,
                CompanionCommand::RepeatMode(RepeatMode::One),
            ),
            // RepeatMode numeric forms & reversed JSON key ordering
            (
                r#"{"command":"repeatMode","data":0}"#,
                CompanionCommand::RepeatMode(RepeatMode::None),
            ),
            (
                r#"{"data":1,"command":"repeatMode"}"#,
                CompanionCommand::RepeatMode(RepeatMode::All),
            ),
            (
                r#"{"data":"ONE","command":"repeatMode"}"#,
                CompanionCommand::RepeatMode(RepeatMode::One),
            ),
            (
                r#"{"command":"repeatMode","data":2}"#,
                CompanionCommand::RepeatMode(RepeatMode::One),
            ),
            (r#"{"command":"shuffle"}"#, CompanionCommand::Shuffle),
            (
                r#"{"command":"playQueueIndex","data":4}"#,
                CompanionCommand::PlayQueueIndex(4),
            ),
            (
                r#"{"command":"changeVideo","data":{"videoId":"abc123XYZ_-","playlistId":"RD123"}}"#,
                CompanionCommand::ChangeVideo(ChangeVideoPayload {
                    video_id: "abc123XYZ_-".into(),
                    playlist_id: Some("RD123".into()),
                }),
            ),
            (
                r#"{"command":"changeVideo","data":{"videoId":"abc123XYZ_-"}}"#,
                CompanionCommand::ChangeVideo(ChangeVideoPayload {
                    video_id: "abc123XYZ_-".into(),
                    playlist_id: None,
                }),
            ),
            (r#"{"command":"toggleLike"}"#, CompanionCommand::ToggleLike),
            (
                r#"{"command":"toggleDislike"}"#,
                CompanionCommand::ToggleDislike,
            ),
        ];

        for (raw, expected) in cases {
            let parsed: CompanionCommand =
                serde_json::from_str(raw).unwrap_or_else(|e| panic!("failed to parse {raw}: {e}"));
            assert_eq!(parsed, expected, "mismatch for {raw}");
        }

        // Verify RepeatMode variants never collapse onto each other across serde + event mapping.
        let modes = [RepeatMode::None, RepeatMode::All, RepeatMode::One];
        let mut mapped = Vec::new();
        for mode in modes {
            let json = serde_json::to_string(&CompanionCommand::RepeatMode(mode)).unwrap();
            let roundtrip: CompanionCommand = serde_json::from_str(&json).unwrap();
            let event = roundtrip.into_integration_event(false).unwrap().unwrap();
            match event {
                IntegrationEvent::SetRepeat(m) => mapped.push(m),
                other => panic!("unexpected event for repeatMode: {other:?}"),
            }
        }
        assert_eq!(
            mapped,
            vec![RepeatMode::None, RepeatMode::All, RepeatMode::One]
        );

        // Reject invalid repeatMode values (no silent fallback/collapse).
        for invalid in [
            r#"{"command":"repeatMode","data":3}"#,
            r#"{"command":"repeatMode","data":-1}"#,
            r#"{"command":"repeatMode","data":"sometimes"}"#,
            r#"{"command":"repeatMode","data":true}"#,
            r#"{"command":"unknownCommand"}"#,
        ] {
            assert!(
                serde_json::from_str::<CompanionCommand>(invalid).is_err(),
                "expected deserialization error for {invalid}"
            );
        }
    }

    #[test]
    fn state_response_maps_snapshot_without_leaking_local_paths() {
        let snapshot = sample_snapshot();
        let state = CompanionStateResponse::from(&snapshot);
        assert_eq!(state.player.track_state, 1);
        assert_eq!(state.player.volume, 75);
        assert_eq!(state.player.repeat_mode, RepeatMode::All);
        assert_eq!(state.playlist_id.as_deref(), Some("PL_SAMPLE"));
        assert_eq!(
            state.video.as_ref().map(|v| v.id.as_str()),
            Some("dQw4w9WgXcQ")
        );

        let serialized = serde_json::to_string(&state).unwrap();
        assert!(!serialized.contains("/secret/local/"));
    }

    #[tokio::test]
    async fn auth_rejection_on_missing_or_invalid_bearer_token() {
        let (_snap_tx, snap_rx) = watch::channel(sample_snapshot());
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let handle =
            CompanionHandle::start_with_config(test_config(false), snap_rx, event_tx).unwrap();
        let base = format!("http://{}", handle.local_addr());
        let client = reqwest::Client::new();

        // /metadata is public
        let meta = client.get(format!("{base}/metadata")).send().await.unwrap();
        assert_eq!(meta.status(), StatusCode::OK);
        let meta_body: MetadataResponse = meta.json().await.unwrap();
        assert_eq!(
            meta_body,
            MetadataResponse {
                api_versions: vec!["v1".into()],
                name: "YTMusic".into(),
            }
        );

        // /api/v1/auth/requestcode returns 403 when pairing is disabled
        let denied_code = client
            .post(format!("{base}/api/v1/auth/requestcode"))
            .json(&AuthRequestCodePayload {
                app_id: "remote-1".into(),
                app_name: "Remote".into(),
                app_version: "1.0.0".into(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(denied_code.status(), StatusCode::FORBIDDEN);

        // Missing Authorization header -> 401 on state, command, and realtime
        assert_eq!(
            client
                .get(format!("{base}/api/v1/state"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .post(format!("{base}/api/v1/command"))
                .json(&serde_json::json!({"command": "playPause"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .get(format!("{base}/api/v1/realtime"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        // Invalid bearer tokens -> 401
        for bad_header in [
            "Bearer not-a-valid-token",
            "Bearer ytmc1.deadbeef.deadbeef",
            "Basic dXNlcjpwYXNz",
            "Bearer ",
        ] {
            assert_eq!(
                client
                    .get(format!("{base}/api/v1/state"))
                    .header(header::AUTHORIZATION, bad_header)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED,
                "expected 401 for Authorization: {bad_header}"
            );
        }

        assert_eq!(
            client
                .get(format!("{base}/api/v1/realtime?token=bogus"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        handle.stop_async().await;
    }

    #[tokio::test]
    async fn pairing_allow_deny_timeout_and_revoke_flow() {
        let (snap_tx, snap_rx) = watch::channel(sample_snapshot());
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let handle =
            CompanionHandle::start_with_config(test_config(true), snap_rx, event_tx).unwrap();
        let base = format!("http://{}", handle.local_addr());
        let client = reqwest::Client::new();

        // --- Flow 1: Deny ---
        let code_resp: AuthRequestCodeResponse = client
            .post(format!("{base}/api/v1/auth/requestcode"))
            .json(&AuthRequestCodePayload {
                app_id: "phone-deny".into(),
                app_name: "Denied Phone".into(),
                app_version: "1.0.0".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(code_resp.code.len(), 4);

        match event_rx.recv().await.unwrap() {
            IntegrationEvent::CompanionAuthRequested {
                app_id,
                app_name,
                app_version,
                code,
            } => {
                assert_eq!(app_id, "phone-deny");
                assert_eq!(app_name, "Denied Phone");
                assert_eq!(app_version, "1.0.0");
                assert_eq!(code, code_resp.code);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let client_deny = client.clone();
        let base_deny = base.clone();
        let deny_code = code_resp.code.clone();
        let deny_task = tokio::spawn(async move {
            client_deny
                .post(format!("{base_deny}/api/v1/auth/request"))
                .json(&AuthRequestPayload {
                    app_id: "phone-deny".into(),
                    code: deny_code,
                })
                .send()
                .await
                .unwrap()
        });

        // Give handler a moment to subscribe, then deny.
        tokio::time::sleep(Duration::from_millis(25)).await;
        handle.respond_pairing(&code_resp.code, PairingDecision::Deny);

        let deny_http = deny_task.await.unwrap();
        assert_eq!(deny_http.status(), StatusCode::FORBIDDEN);
        assert!(handle.list_authorized_apps().is_empty());

        // --- Flow 2: Allow + State + Command + Revoke ---
        let allow_code_resp: AuthRequestCodeResponse = client
            .post(format!("{base}/api/v1/auth/requestcode"))
            .json(&AuthRequestCodePayload {
                app_id: "stream-deck".into(),
                app_name: "Desk Controller".into(),
                app_version: "2.1.0".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let _ = event_rx.recv().await.unwrap();

        let client_allow = client.clone();
        let base_allow = base.clone();
        let allow_code = allow_code_resp.code.clone();
        let allow_task = tokio::spawn(async move {
            client_allow
                .post(format!("{base_allow}/api/v1/auth/request"))
                .json(&AuthRequestPayload {
                    app_id: "stream-deck".into(),
                    code: allow_code,
                })
                .send()
                .await
                .unwrap()
        });

        tokio::time::sleep(Duration::from_millis(25)).await;
        handle.respond_pairing(&allow_code_resp.code, PairingDecision::Allow);

        let allow_http = allow_task.await.unwrap();
        assert_eq!(allow_http.status(), StatusCode::OK);
        let token_resp: AuthTokenResponse = allow_http.json().await.unwrap();
        assert!(token_resp.token.starts_with("ytmc1."));

        // Authorized app is listed
        let apps = handle.list_authorized_apps();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].app_id, "stream-deck");

        // Reusing the same pairing code fails
        let replay = client
            .post(format!("{base}/api/v1/auth/request"))
            .json(&AuthRequestPayload {
                app_id: "stream-deck".into(),
                code: allow_code_resp.code.clone(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);

        // Authorized GET /api/v1/state works
        let state_http = client
            .get(format!("{base}/api/v1/state"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", token_resp.token),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(state_http.status(), StatusCode::OK);
        let state_body: CompanionStateResponse = state_http.json().await.unwrap();
        assert_eq!(state_body.player.volume, 75);
        assert_eq!(state_body.player.repeat_mode, RepeatMode::All);

        // Authorized POST /api/v1/command forwards RepeatMode::One cleanly
        let cmd_http = client
            .post(format!("{base}/api/v1/command"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", token_resp.token),
            )
            .json(&serde_json::json!({"command": "repeatMode", "data": "one"}))
            .send()
            .await
            .unwrap();
        assert_eq!(cmd_http.status(), StatusCode::NO_CONTENT);
        assert!(matches!(
            event_rx.recv().await.unwrap(),
            IntegrationEvent::SetRepeat(RepeatMode::One)
        ));

        // WebSocket /api/v1/realtime upgrades with ?token=... and receives live snapshot updates
        let mut ws_stream = tokio::net::TcpStream::connect(handle.local_addr())
            .await
            .unwrap();
        let upgrade_req = format!(
            "GET /api/v1/realtime?token={} HTTP/1.1\r\n\
             Host: {}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n",
            token_resp.token,
            handle.local_addr()
        );
        ws_stream.write_all(upgrade_req.as_bytes()).await.unwrap();

        let (handshake, initial_extra) = read_http_response_headers(&mut ws_stream).await;
        assert!(
            handshake.starts_with("HTTP/1.1 101"),
            "unexpected handshake: {handshake}"
        );
        let mut buf = initial_extra;
        let first_frame = read_ws_text_frame(&mut ws_stream, &mut buf).await;
        let first_state: CompanionStateResponse = serde_json::from_str(&first_frame).unwrap();
        assert_eq!(first_state.player.volume, 75);

        // Push a live snapshot update and verify WebSocket broadcast receives it
        let mut updated = sample_snapshot();
        updated.volume = 0.40;
        updated.repeat = RepeatMode::One;
        snap_tx.send(updated).unwrap();

        let second_frame = read_ws_text_frame(&mut ws_stream, &mut buf).await;
        let second_state: CompanionStateResponse = serde_json::from_str(&second_frame).unwrap();
        assert_eq!(second_state.player.volume, 40);
        assert_eq!(second_state.player.repeat_mode, RepeatMode::One);

        // Revoking token immediately invalidates HTTP access
        handle.revoke_token("stream-deck");
        assert!(handle.list_authorized_apps().is_empty());
        let after_revoke = client
            .get(format!("{base}/api/v1/state"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", token_resp.token),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);

        drop(ws_stream);
        handle.stop_async().await;
    }

    #[tokio::test]
    async fn pairing_timeout_returns_408_and_stop_releases_port() {
        let (_snap_tx, snap_rx) = watch::channel(PlayerSnapshot::default());
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let mut cfg = test_config(true);
        cfg.pairing_ttl = Duration::from_millis(80);

        let handle = CompanionHandle::start_with_config(cfg, snap_rx, event_tx).unwrap();
        let bound_addr = handle.local_addr();
        let base = format!("http://{bound_addr}");
        let client = reqwest::Client::new();

        let code_resp: AuthRequestCodeResponse = client
            .post(format!("{base}/api/v1/auth/requestcode"))
            .json(&AuthRequestCodePayload {
                app_id: "slow-app".into(),
                app_name: "Slow Client".into(),
                app_version: "1.0.0".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let timed_out = client
            .post(format!("{base}/api/v1/auth/request"))
            .json(&AuthRequestPayload {
                app_id: "slow-app".into(),
                code: code_resp.code,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(timed_out.status(), StatusCode::REQUEST_TIMEOUT);

        // Stopping gracefully releases the TCP port immediately so it can be rebound.
        handle.stop_async().await;
        let rebound = std::net::TcpListener::bind(bound_addr);
        assert!(
            rebound.is_ok(),
            "expected port {bound_addr} to be released after stop"
        );
    }

    #[test]
    fn command_validation_and_idempotent_mute_unmute() {
        // Mute/unmute adapt cleanly to current muted state without double-toggling.
        assert!(matches!(
            CompanionCommand::Mute.into_integration_event(false),
            Ok(Some(IntegrationEvent::ToggleMute))
        ));
        assert!(matches!(
            CompanionCommand::Mute.into_integration_event(true),
            Ok(None)
        ));
        assert!(matches!(
            CompanionCommand::Unmute.into_integration_event(true),
            Ok(Some(IntegrationEvent::ToggleMute))
        ));
        assert!(matches!(
            CompanionCommand::Unmute.into_integration_event(false),
            Ok(None)
        ));

        // Volume & seek validation reject invalid ranges.
        assert!(
            CompanionCommand::SetVolume(-1.0)
                .into_integration_event(false)
                .is_err()
        );
        assert!(
            CompanionCommand::SetVolume(101.0)
                .into_integration_event(false)
                .is_err()
        );
        assert!(
            CompanionCommand::SetVolume(f32::NAN)
                .into_integration_event(false)
                .is_err()
        );
        assert!(matches!(
            CompanionCommand::SetVolume(50.0).into_integration_event(false),
            Ok(Some(IntegrationEvent::SetVolume(v))) if (v - 0.5).abs() < 1e-6
        ));
        assert!(
            CompanionCommand::SeekTo(-0.5)
                .into_integration_event(false)
                .is_err()
        );
        assert!(
            CompanionCommand::SeekTo(f64::INFINITY)
                .into_integration_event(false)
                .is_err()
        );
        assert!(
            CompanionCommand::ChangeVideo(ChangeVideoPayload {
                video_id: "   ".into(),
                playlist_id: None,
            })
            .into_integration_event(false)
            .is_err()
        );
    }

    #[test]
    fn sync_start_outside_tokio_with_best_effort_mdns_and_clean_stop() {
        let (_snap_tx, snap_rx) = watch::channel(PlayerSnapshot::default());
        let (event_tx, _event_rx) = mpsc::unbounded_channel();

        // Exercises exact CompanionHandle::start signature outside a Tokio runtime,
        // including best-effort mDNS registration and synchronous stop() port release.
        let handle = CompanionHandle::start(0, false, snap_rx, event_tx).unwrap();
        let bound_addr = handle.local_addr();
        assert_eq!(bound_addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(!handle.allow_pairing());
        handle.set_allow_pairing(true);
        assert!(handle.allow_pairing());

        handle.stop();
        let rebound = std::net::TcpListener::bind(bound_addr);
        assert!(
            rebound.is_ok(),
            "expected port {bound_addr} to be released synchronously after stop()"
        );
    }

    #[tokio::test]
    async fn disabling_pairing_cancels_in_flight_request_and_ws_header_auth_works() {
        let (_snap_tx, snap_rx) = watch::channel(sample_snapshot());
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let handle =
            CompanionHandle::start_with_config(test_config(true), snap_rx, event_tx).unwrap();
        let base = format!("http://{}", handle.local_addr());
        let client = reqwest::Client::new();

        // Start a pairing wait, then disable pairing -> in-flight wait cancels with 403.
        let code_resp: AuthRequestCodeResponse = client
            .post(format!("{base}/api/v1/auth/requestcode"))
            .json(&AuthRequestCodePayload {
                app_id: "cancel-app".into(),
                app_name: "Cancel Client".into(),
                app_version: "1.0.0".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let c2 = client.clone();
        let b2 = base.clone();
        let c_code = code_resp.code.clone();
        let wait_task = tokio::spawn(async move {
            c2.post(format!("{b2}/api/v1/auth/request"))
                .json(&AuthRequestPayload {
                    app_id: "cancel-app".into(),
                    code: c_code,
                })
                .send()
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        handle.set_allow_pairing(false);
        assert_eq!(wait_task.await.unwrap().status(), StatusCode::FORBIDDEN);

        // Re-enable pairing, pre-approve before /auth/request, and verify Authorization header on WS.
        handle.set_allow_pairing(true);
        let code_resp: AuthRequestCodeResponse = client
            .post(format!("{base}/api/v1/auth/requestcode"))
            .json(&AuthRequestCodePayload {
                app_id: "ws-header-app".into(),
                app_name: "WS Header Client".into(),
                app_version: "1.0.0".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        handle.respond_pairing(&code_resp.code, PairingDecision::Allow);
        let token_resp: AuthTokenResponse = client
            .post(format!("{base}/api/v1/auth/request"))
            .json(&AuthRequestPayload {
                app_id: "ws-header-app".into(),
                code: code_resp.code,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let mut ws_stream = tokio::net::TcpStream::connect(handle.local_addr())
            .await
            .unwrap();
        let upgrade_req = format!(
            "GET /api/v1/realtime HTTP/1.1\r\n\
             Host: {}\r\n\
             Authorization: Bearer {}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n",
            handle.local_addr(),
            token_resp.token
        );
        ws_stream.write_all(upgrade_req.as_bytes()).await.unwrap();
        let (handshake, mut buf) = read_http_response_headers(&mut ws_stream).await;
        assert!(handshake.starts_with("HTTP/1.1 101"));
        let first_frame = read_ws_text_frame(&mut ws_stream, &mut buf).await;
        let state: CompanionStateResponse = serde_json::from_str(&first_frame).unwrap();
        assert_eq!(state.player.volume, 75);

        drop(ws_stream);
        handle.stop_async().await;
    }

    async fn read_http_response_headers(stream: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
        let mut data = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0, "EOF before HTTP headers completed");
            data.extend_from_slice(&chunk[..n]);
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let header_str = String::from_utf8(data[..pos].to_vec()).unwrap();
                let extra = data[pos + 4..].to_vec();
                return (header_str, extra);
            }
        }
    }

    async fn read_ws_text_frame(stream: &mut tokio::net::TcpStream, buf: &mut Vec<u8>) -> String {
        async fn ensure_bytes(
            stream: &mut tokio::net::TcpStream,
            buf: &mut Vec<u8>,
            needed: usize,
        ) {
            let mut tmp = [0u8; 1024];
            while buf.len() < needed {
                let n = stream.read(&mut tmp).await.unwrap();
                assert!(n > 0, "unexpected EOF while reading WebSocket frame");
                buf.extend_from_slice(&tmp[..n]);
            }
        }

        ensure_bytes(stream, buf, 2).await;
        let opcode = buf[0] & 0x0f;
        assert_eq!(opcode, 0x1, "expected text WebSocket frame");
        let len_byte = buf[1] & 0x7f;
        let (header_len, payload_len) = if len_byte < 126 {
            (2usize, len_byte as usize)
        } else if len_byte == 126 {
            ensure_bytes(stream, buf, 4).await;
            let len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
            (4usize, len)
        } else {
            ensure_bytes(stream, buf, 10).await;
            let len = u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]) as usize;
            (10usize, len)
        };

        ensure_bytes(stream, buf, header_len + payload_len).await;
        let payload = buf[header_len..header_len + payload_len].to_vec();
        buf.drain(..header_len + payload_len);
        String::from_utf8(payload).unwrap()
    }
}

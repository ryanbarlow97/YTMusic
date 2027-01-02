use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::{Stream, StreamExt};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::error::{CoreError, CoreResult};
use crate::streams::build_ytdlp_command;
use crate::types::{
    ActiveCollectionSet, CollectionDownloadProgress, CollectionDownloadState,
    DownloadCollectionRequest, DownloadJob, DownloadJobStatus, DownloadQuality, DownloadSnapshot,
    DownloadTrackRequest, DownloadedCollection, DownloadedTrack, EngineStatus, ResolvedStream,
};

/// Sentinel value stored in [`DownloadedTrack::collection_ids`] to indicate the user
/// downloaded a track individually (outside of any album/playlist collection).
///
/// Keeping standalone ownership inside `collection_ids` ensures deleting a collection
/// never deletes a track the user also downloaded standalone, without requiring schema
/// changes to [`DownloadedTrack`].
pub const STANDALONE_COLLECTION_ID: &str = "__standalone__";

/// Maximum concurrent track downloads allowed by default.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;

/// Maximum UTF-8 byte length for generated offline track filenames.
/// Kept well below the 255-byte limit of ext4, APFS, and NTFS even after appending
/// temporary `.part.<uuid>` suffixes.
pub const MAX_FILENAME_BYTES: usize = 140;

const PROGRESS_THROTTLE: Duration = Duration::from_millis(200);
const COVER_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const ENGINE_DETECT_TIMEOUT: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// Decoupled Persistence & Stream Resolution Traits
// ---------------------------------------------------------------------------

/// Persistence contract for offline tracks and collections.
///
/// Implemented by the storage layer so `downloads` stays decoupled from SQLite details
/// and can be unit-tested with lightweight in-memory stores.
pub trait DownloadPersistence: Send + Sync {
    fn upsert_track(&self, track: &DownloadedTrack) -> CoreResult<()>;
    fn delete_track(&self, video_id: &str) -> CoreResult<()>;
    fn upsert_collection(&self, collection: &DownloadedCollection) -> CoreResult<()>;
    fn delete_collection(&self, collection_id: &str) -> CoreResult<()>;

    /// Batch-persists multiple tracks in one call (override to wrap in a transaction).
    fn upsert_tracks(&self, tracks: &[DownloadedTrack]) -> CoreResult<()> {
        for track in tracks {
            self.upsert_track(track)?;
        }
        Ok(())
    }

    /// Loads previously persisted tracks on startup.
    fn load_tracks(&self) -> CoreResult<Vec<DownloadedTrack>> {
        Ok(Vec::new())
    }

    /// Loads previously persisted collections on startup.
    fn load_collections(&self) -> CoreResult<Vec<DownloadedCollection>> {
        Ok(Vec::new())
    }
}

/// No-op persistence backend for ephemeral or purely in-memory usage.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopDownloadPersistence;

impl DownloadPersistence for NoopDownloadPersistence {
    fn upsert_track(&self, _track: &DownloadedTrack) -> CoreResult<()> {
        Ok(())
    }

    fn delete_track(&self, _video_id: &str) -> CoreResult<()> {
        Ok(())
    }

    fn upsert_collection(&self, _collection: &DownloadedCollection) -> CoreResult<()> {
        Ok(())
    }

    fn delete_collection(&self, _collection_id: &str) -> CoreResult<()> {
        Ok(())
    }
}

/// Boxed future returned when resolving a track's downloadable media stream.
pub type ResolveStreamFuture = Pin<Box<dyn Future<Output = CoreResult<ResolvedStream>> + Send>>;

/// Closure-based stream resolver hook used to decouple `DownloadManager` from concrete
/// stream resolution implementations.
pub type ResolveStreamFn =
    Arc<dyn Fn(String, DownloadQuality) -> ResolveStreamFuture + Send + Sync>;

/// Trait alternative to [`ResolveStreamFn`] for stateful stream resolvers.
pub trait DownloadResolver: Send + Sync {
    fn resolve_stream(&self, video_id: String, quality: DownloadQuality) -> ResolveStreamFuture;
}

impl DownloadResolver for ResolveStreamFn {
    fn resolve_stream(&self, video_id: String, quality: DownloadQuality) -> ResolveStreamFuture {
        (self)(video_id, quality)
    }
}

impl<F> DownloadResolver for F
where
    F: Fn(String, DownloadQuality) -> ResolveStreamFuture + Send + Sync,
{
    fn resolve_stream(&self, video_id: String, quality: DownloadQuality) -> ResolveStreamFuture {
        (self)(video_id, quality)
    }
}

// ---------------------------------------------------------------------------
// UTF-8 Byte-Safe Filenames
// ---------------------------------------------------------------------------

/// Builds a portable, UTF-8 byte-safe filename of the form `"{safe_stem} [{video_id}].{ext}"`.
///
/// Guarantees:
/// - Strips control characters and OS-forbidden path characters (`/ \ : * ? " < > |`).
/// - Collapses consecutive spaces and dots and trims leading/trailing dots and spaces.
/// - Prefixes Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`,
///   `LPT1`..`LPT9`, case-insensitive) with `_`.
/// - Truncates the stem strictly on UTF-8 character boundaries so the final filename is
///   always `<= 140` bytes (`MAX_FILENAME_BYTES`).
pub fn safe_filename(title: &str, video_id: &str, ext: &str) -> String {
    let safe_id = sanitize_identifier(video_id, 64, "track");
    let safe_ext = sanitize_extension(ext, 16, "m4a");
    let suffix = format!(" [{safe_id}].{safe_ext}");
    let max_stem_bytes = MAX_FILENAME_BYTES.saturating_sub(suffix.len());

    let mut stem = sanitize_title_stem(title);
    if is_windows_reserved_name(&stem) {
        stem.insert(0, '_');
    }

    stem = truncate_utf8_bytes(&stem, max_stem_bytes).to_string();
    stem = trim_edges(&stem).to_string();

    if stem.is_empty() {
        stem = truncate_utf8_bytes("track", max_stem_bytes).to_string();
    }

    if is_windows_reserved_name(&stem) {
        stem.insert(0, '_');
        stem = truncate_utf8_bytes(&stem, max_stem_bytes).to_string();
        stem = trim_edges(&stem).to_string();
    }

    format!("{stem}{suffix}")
}

fn sanitize_title_stem(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }

    // Collapse runs of whitespace into a single ASCII space and runs of dots into a single dot.
    let mut collapsed = String::with_capacity(cleaned.len());
    let mut prev_space = false;
    let mut prev_dot = false;
    for ch in cleaned.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
            prev_dot = false;
        } else if ch == '.' {
            if !prev_dot {
                collapsed.push('.');
                prev_dot = true;
            }
            prev_space = false;
        } else {
            collapsed.push(ch);
            prev_space = false;
            prev_dot = false;
        }
    }

    let trimmed = trim_edges(&collapsed);
    if trimmed.is_empty() {
        "track".to_string()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_identifier(raw: &str, max_bytes: usize, fallback: &str) -> String {
    let filtered: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let truncated = truncate_utf8_bytes(&filtered, max_bytes);
    if truncated.is_empty() {
        fallback.to_string()
    } else {
        truncated.to_string()
    }
}

fn sanitize_extension(raw: &str, max_bytes: usize, fallback: &str) -> String {
    let filtered: String = raw
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let truncated = truncate_utf8_bytes(&filtered, max_bytes);
    if truncated.is_empty() {
        fallback.to_string()
    } else {
        truncated.to_string()
    }
}

fn trim_edges(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '.')
}

fn is_windows_reserved_name(stem: &str) -> bool {
    let candidate = stem
        .split('.')
        .next()
        .unwrap_or(stem)
        .trim_matches(|c: char| c.is_whitespace() || c == '.');
    if candidate.is_empty() || candidate.len() > 4 {
        return false;
    }
    let upper = candidate.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = 0;
    for (idx, ch) in s.char_indices() {
        let next = idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    &s[..end]
}

// ---------------------------------------------------------------------------
// Humanized End-User Error Mapping
// ---------------------------------------------------------------------------

/// Translates raw downloader, HTTP, I/O, or engine errors into concise, end-user messages.
///
/// Never leaks CLI flags (such as `--list-formats` or `--cookies`), stack traces, URLs,
/// or raw stderr dumps.
pub fn humanize_download_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();

    // 1. Cancellation
    if lower.contains("cancelled") || lower.contains("canceled") || lower.contains("aborted") {
        return "Download cancelled.".to_string();
    }

    // 2. Disk full / storage exhaustion
    if lower.contains("enospc")
        || lower.contains("no space left")
        || lower.contains("disk full")
        || lower.contains("storage full")
        || lower.contains("not enough space")
        || lower.contains("os error 28")
        || lower.contains("os error 112")
    {
        return "Not enough disk space to save this download.".to_string();
    }

    // 3. Filesystem permissions / read-only storage
    if lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("eacces")
        || lower.contains("eperm")
        || lower.contains("erofs")
        || lower.contains("read-only file system")
    {
        return "Cannot write to the download folder. Check folder permissions.".to_string();
    }

    // 4. Missing download engine / binary
    let mentions_engine = lower.contains("yt-dlp") || lower.contains("download engine");
    let engine_missing_hint = lower.contains("not found")
        || lower.contains("not installed")
        || lower.contains("missing")
        || lower.contains("no such file")
        || lower.contains("enoent")
        || lower.contains("cannot find")
        || lower.contains("program not found")
        || lower.contains("failed to spawn")
        || lower.contains("could not start");
    if mentions_engine && engine_missing_hint {
        return "The download engine is not installed or could not be started.".to_string();
    }

    // 5. Offline mode
    if lower.contains("offline") {
        return "You are currently offline. Reconnect to download tracks.".to_string();
    }

    // 6. Format unavailable (strip CLI hints like --list-formats)
    if lower.contains("requested format")
        || lower.contains("--list-formats")
        || lower.contains("list-formats")
        || lower.contains("format is not available")
        || lower.contains("format not available")
        || lower.contains("no audio format")
        || lower.contains("no downloadable format")
        || lower.contains("no playable stream")
        || lower.contains("no suitable stream")
    {
        return "No downloadable audio format is available for this track.".to_string();
    }

    // 7. Sign-in / age restriction / private / membership
    if lower.contains("private video") || lower.contains("this video is private") {
        return "This track is private and cannot be downloaded.".to_string();
    }
    if lower.contains("members-only")
        || lower.contains("members only")
        || lower.contains("join this channel")
    {
        return "This track requires a channel membership or subscription.".to_string();
    }
    if lower.contains("age-restricted")
        || lower.contains("age restricted")
        || lower.contains("confirm your age")
        || lower.contains("sign in")
        || lower.contains("login required")
        || lower.contains("auth required")
        || lower.contains("authentication required")
        || lower.contains("--cookies")
        || lower.contains("cookies-from-browser")
        || lower.contains("not a bot")
    {
        return "Sign in is required to download this track.".to_string();
    }

    // 8. Geo-restrictions
    if lower.contains("in your country")
        || lower.contains("in your region")
        || lower.contains("geo-restricted")
        || lower.contains("geo restricted")
        || lower.contains("geo-blocked")
        || lower.contains("geoblocked")
    {
        return "This track is not available in your region.".to_string();
    }

    // 9. Live streams / premieres
    if lower.contains("live event")
        || lower.contains("live stream")
        || lower.contains("premieres in")
        || lower.contains("is live")
    {
        return "Live streams and upcoming premieres cannot be downloaded.".to_string();
    }

    // 10. Rate limits (HTTP 429)
    if lower.contains("429")
        || lower.contains("too many requests")
        || lower.contains("rate limit")
        || lower.contains("rate-limit")
    {
        return "Too many requests right now. Please try again in a moment.".to_string();
    }

    // 11. Forbidden / expired stream (HTTP 403)
    if lower.contains("403")
        || lower.contains("forbidden")
        || lower.contains("expired")
        || lower.contains("nsig")
    {
        return "Download access was denied or the stream link expired. Try again.".to_string();
    }

    // 12. Timeout
    if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("deadline has elapsed")
    {
        return "The download timed out. Check your connection and try again.".to_string();
    }

    // 13. Network / DNS / transport failures
    if lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("name or service not known")
        || lower.contains("nodename nor servname")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("network is unreachable")
        || lower.contains("broken pipe")
        || lower.contains("unexpected eof")
        || lower.contains("network error")
        || lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("socket")
        || lower.contains("reqwest")
        || lower.contains("hyper")
    {
        return "Network error while downloading. Check your connection and try again.".to_string();
    }

    // 14. Track unavailable / removed / 404
    if lower.contains("video unavailable")
        || lower.contains("track unavailable")
        || lower.contains("has been removed")
        || lower.contains("copyright")
        || lower.contains("404")
        || lower.contains("not found")
    {
        return "This track is no longer available.".to_string();
    }

    // 15. Safe fallback (never expose raw stderr, flags, paths, or stack traces)
    "Download failed. Please try again.".to_string()
}

// ---------------------------------------------------------------------------
// Collection Download Progress
// ---------------------------------------------------------------------------

/// How far the download of an album or a playlist is. `track_ids` are the songs that its page has loaded,
/// for when it was never downloaded.
///
/// Songs can be in several lists, so one only counts as being downloaded once it was asked for itself.
/// Without songs the state is always [`CollectionDownloadState::None`].
pub fn collection_progress(
    snapshot: &DownloadSnapshot,
    collection_id: &str,
    track_ids: &[String],
) -> CollectionDownloadProgress {
    let saved = snapshot
        .collections
        .get(collection_id)
        .filter(|collection| !collection.track_ids.is_empty());
    let track_ids = saved.map_or(track_ids, |collection| &collection.track_ids);
    if track_ids.is_empty() {
        return CollectionDownloadProgress {
            total: 0,
            done: 0,
            percent: 0,
            state: CollectionDownloadState::None,
        };
    }

    let active: HashMap<&str, &DownloadJob> = snapshot
        .jobs
        .iter()
        .filter(|job| {
            matches!(
                job.status,
                DownloadJobStatus::Queued | DownloadJobStatus::Downloading
            )
        })
        .map(|job| (job.video_id.as_str(), job))
        .collect();
    let any_active = active.values().any(|job| {
        job.collection_id.as_deref() == Some(collection_id)
            || job.owners.iter().any(|owner| owner == collection_id)
    });

    let total = track_ids.len();
    let mut done = 0usize;
    let mut progress_sum = 0u64;
    for track_id in track_ids {
        if snapshot.tracks.contains_key(track_id) {
            done += 1;
            progress_sum += 100;
        } else if let Some(job) = active.get(track_id.as_str()) {
            progress_sum += u64::from(job.progress.min(100));
        }
    }

    let percent = ((progress_sum as f64) / (total as f64))
        .round()
        .clamp(0.0, 100.0) as u8;

    let state = if any_active {
        CollectionDownloadState::Downloading
    } else if saved.is_none() {
        CollectionDownloadState::None
    } else if done == total {
        CollectionDownloadState::Done
    } else if done > 0 {
        CollectionDownloadState::Partial
    } else {
        CollectionDownloadState::None
    };

    CollectionDownloadProgress {
        total,
        done,
        percent,
        state,
    }
}

// ---------------------------------------------------------------------------
// DownloadManager Implementation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct InternalJob {
    request: DownloadTrackRequest,
    collection_id: Option<String>,
    pending_refs: HashSet<String>,
    status: DownloadJobStatus,
    progress: u8,
    speed: Option<String>,
    error: Option<String>,
    generation: u64,
}

impl InternalJob {
    fn to_public(&self) -> DownloadJob {
        DownloadJob {
            video_id: self.request.video_id.clone(),
            title: self.request.title.clone(),
            artist: format_artists(&self.request),
            thumb_url: self.request.thumb_url.clone(),
            collection_id: self.collection_id.clone(),
            owners: self.pending_refs.iter().cloned().collect(),
            status: self.status,
            progress: self.progress,
            speed: self.speed.clone(),
            error: self.error.clone(),
        }
    }
}

struct ManagerState {
    tracks: HashMap<String, DownloadedTrack>,
    collections: HashMap<String, DownloadedCollection>,
    jobs: Vec<InternalJob>,
    paused: bool,
    directory: PathBuf,
    quality: DownloadQuality,
    max_concurrent: usize,
    active_handles: HashMap<String, AbortHandle>,
    active_generations: HashMap<String, u64>,
    active_collections: ActiveCollectionSet,
    next_generation: u64,
    engine_status: EngineStatus,
    engine_version: Option<String>,
}

struct DownloadManagerInner {
    state: Mutex<ManagerState>,
    persist_lock: Mutex<()>,
    detect_lock: AsyncMutex<()>,
    tx: watch::Sender<DownloadSnapshot>,
    resolver: ResolveStreamFn,
    persistence: Option<Arc<dyn DownloadPersistence>>,
    http: reqwest::Client,
    bin_dir: Option<PathBuf>,
}

/// Thread-safe, clonable offline download manager.
///
/// Coordinates concurrent chunked HTTP downloads, cover caching, ref-counted track and
/// collection lifecycle, safe cancellation, and reactive UI snapshots via `tokio::sync::watch`.
#[derive(Clone)]
pub struct DownloadManager {
    inner: Arc<DownloadManagerInner>,
}

impl DownloadManager {
    /// Creates a new `DownloadManager` backed by a stream resolver closure and optional persistence.
    pub fn new(
        directory: PathBuf,
        quality: DownloadQuality,
        resolver: ResolveStreamFn,
        persistence: Option<Arc<dyn DownloadPersistence>>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self::build(directory, quality, resolver, persistence, http, None)
    }

    /// Creates a new `DownloadManager` from a [`DownloadResolver`] trait object.
    pub fn with_resolver(
        directory: PathBuf,
        quality: DownloadQuality,
        resolver: Arc<dyn DownloadResolver>,
        persistence: Option<Arc<dyn DownloadPersistence>>,
    ) -> Self {
        let resolver_fn: ResolveStreamFn =
            Arc::new(move |video_id, q| resolver.resolve_stream(video_id, q));
        Self::new(directory, quality, resolver_fn, persistence)
    }

    /// Creates a new `DownloadManager` with a custom HTTP client and optional managed binary directory.
    pub fn with_client_and_bin_dir(
        directory: PathBuf,
        quality: DownloadQuality,
        resolver: ResolveStreamFn,
        persistence: Option<Arc<dyn DownloadPersistence>>,
        http: reqwest::Client,
        bin_dir: Option<PathBuf>,
    ) -> Self {
        Self::build(directory, quality, resolver, persistence, http, bin_dir)
    }

    fn build(
        directory: PathBuf,
        quality: DownloadQuality,
        resolver: ResolveStreamFn,
        persistence: Option<Arc<dyn DownloadPersistence>>,
        http: reqwest::Client,
        bin_dir: Option<PathBuf>,
    ) -> Self {
        let mut tracks_map = HashMap::new();
        let mut collections_map = HashMap::new();

        if let Some(store) = &persistence {
            match store.load_tracks() {
                Ok(loaded) => {
                    for track in loaded {
                        tracks_map.insert(track.video_id.clone(), track);
                    }
                }
                Err(err) => {
                    tracing::warn!("failed to load persisted download tracks: {err}");
                }
            }
            match store.load_collections() {
                Ok(loaded) => {
                    for col in loaded {
                        collections_map.insert(col.id.clone(), col);
                    }
                }
                Err(err) => {
                    tracing::warn!("failed to load persisted download collections: {err}");
                }
            }
        }

        normalize_hydrated_refs(&mut tracks_map, &collections_map);

        let state = ManagerState {
            tracks: tracks_map,
            collections: collections_map,
            jobs: Vec::new(),
            paused: false,
            directory,
            quality,
            max_concurrent: MAX_CONCURRENT_DOWNLOADS,
            active_handles: HashMap::new(),
            active_generations: HashMap::new(),
            active_collections: HashSet::new(),
            next_generation: 0,
            engine_status: EngineStatus::Missing,
            engine_version: None,
        };

        let initial_snapshot = build_snapshot(&state);
        let (tx, _rx) = watch::channel(initial_snapshot);

        Self {
            inner: Arc::new(DownloadManagerInner {
                state: Mutex::new(state),
                persist_lock: Mutex::new(()),
                detect_lock: AsyncMutex::new(()),
                tx,
                resolver,
                persistence,
                http,
                bin_dir,
            }),
        }
    }

    /// Returns the latest download snapshot.
    pub fn snapshot(&self) -> DownloadSnapshot {
        self.inner.tx.borrow().clone()
    }

    /// Subscribes to reactive [`DownloadSnapshot`] updates.
    pub fn subscribe(&self) -> watch::Receiver<DownloadSnapshot> {
        self.inner.tx.subscribe()
    }

    /// Returns the current download directory.
    pub fn directory(&self) -> PathBuf {
        self.lock_state().directory.clone()
    }

    /// Returns the configured download quality.
    pub fn quality(&self) -> DownloadQuality {
        self.lock_state().quality
    }

    /// Updates the download quality used for newly started downloads.
    pub fn set_quality(&self, quality: DownloadQuality) {
        let mut state = self.lock_state();
        state.quality = quality;
    }

    /// Returns whether the download queue is currently paused.
    pub fn is_paused(&self) -> bool {
        self.lock_state().paused
    }

    /// Returns the set of collection IDs that currently have queued or active jobs.
    pub fn active_collections(&self) -> ActiveCollectionSet {
        self.lock_state().active_collections.clone()
    }

    /// Updates engine status metadata (e.g., when an external updater runs).
    pub fn set_engine_status(&self, status: EngineStatus, version: Option<String>) {
        let mut state = self.lock_state();
        state.engine_status = status;
        state.engine_version = version;
        self.publish_snapshot(&state);
    }

    /// Resolves the on-disk audio file path for a downloaded track, returning `None` if
    /// not downloaded or if the file no longer exists on disk.
    pub fn resolve_local_file(&self, video_id: &str) -> Option<PathBuf> {
        let state = self.lock_state();
        let track = state.tracks.get(video_id)?;
        let path = resolve_stored_path(&state.directory, &track.file);
        if path.is_file() { Some(path) } else { None }
    }

    /// Resolves the on-disk cached cover image path for a downloaded track, returning `None`
    /// if no local cover is cached or the file is missing.
    pub fn resolve_local_cover(&self, video_id: &str) -> Option<PathBuf> {
        let state = self.lock_state();
        let track = state.tracks.get(video_id)?;
        let cover = track.cover.as_deref()?;
        if is_remote_url(cover) {
            return None;
        }
        let path = resolve_stored_path(&state.directory, cover);
        if path.is_file() { Some(path) } else { None }
    }

    /// Probes the download engine (`yt-dlp --version`) under `detect_lock` and updates
    /// [`DownloadSnapshot::engine_status`] and [`DownloadSnapshot::engine_version`].
    pub async fn detect_engine(&self) -> (EngineStatus, Option<String>) {
        let _guard = self.inner.detect_lock.lock().await;

        let binary = self.locate_engine_binary();
        let output = tokio::time::timeout(
            ENGINE_DETECT_TIMEOUT,
            build_ytdlp_command(&binary).arg("--version").output(),
        )
        .await;

        let (status, version) = match output {
            Ok(Ok(out)) if out.status.success() => {
                let raw = String::from_utf8_lossy(&out.stdout);
                let ver = raw
                    .lines()
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                (EngineStatus::Ready, ver)
            }
            _ => (EngineStatus::Missing, None),
        };

        let mut state = self.lock_state();
        state.engine_status = status;
        state.engine_version = version.clone();
        self.publish_snapshot(&state);
        (status, version)
    }

    /// Enqueues an individual track download (standalone ownership).
    ///
    /// If the track is already downloaded on disk, attaches standalone ownership without
    /// re-downloading. If a failed job exists for the track, resets it to `Queued`.
    pub fn enqueue_track(&self, req: DownloadTrackRequest) -> CoreResult<()> {
        if req.video_id.trim().is_empty() {
            return Err(CoreError::Other("video_id cannot be empty".into()));
        }

        let mut track_to_persist: Option<DownloadedTrack> = None;
        let mut should_pump = false;

        {
            let mut state = self.lock_state();
            let dir = state.directory.clone();

            let already_on_disk = state
                .tracks
                .get(&req.video_id)
                .is_some_and(|t| resolve_stored_path(&dir, &t.file).is_file());

            if already_on_disk {
                if let Some(existing) = state.tracks.get_mut(&req.video_id)
                    && add_unique_ref(&mut existing.collection_ids, STANDALONE_COLLECTION_ID)
                {
                    track_to_persist = Some(existing.clone());
                    self.publish_snapshot(&state);
                }
            } else {
                // If an entry existed in tracks without a file on disk, heal it while keeping refs.
                let mut inherited_refs = HashSet::new();
                if let Some(stale) = state.tracks.remove(&req.video_id) {
                    for cid in stale.collection_ids {
                        inherited_refs.insert(cid);
                    }
                }
                inherited_refs.insert(STANDALONE_COLLECTION_ID.to_string());

                if let Some(job) = state
                    .jobs
                    .iter_mut()
                    .find(|j| j.request.video_id == req.video_id)
                {
                    job.pending_refs.extend(inherited_refs);
                    if job.status == DownloadJobStatus::Failed {
                        job.status = DownloadJobStatus::Queued;
                        job.progress = 0;
                        job.speed = None;
                        job.error = None;
                        should_pump = true;
                    }
                } else {
                    state.jobs.push(InternalJob {
                        request: req,
                        collection_id: None,
                        pending_refs: inherited_refs,
                        status: DownloadJobStatus::Queued,
                        progress: 0,
                        speed: None,
                        error: None,
                        generation: 0,
                    });
                    should_pump = true;
                }

                recompute_active_collections(&mut state);
                self.publish_snapshot(&state);
            }
        }

        if let Some(track) = track_to_persist {
            self.persist_upsert_track(&track)?;
        }

        if should_pump {
            self.pump_queue();
        }

        Ok(())
    }

    /// Enqueues a collection (album, playlist, or podcast) and all missing tracks.
    ///
    /// Persists collection metadata and any newly referenced already-downloaded tracks in
    /// one batch per enqueue call (avoiding O(N) disk sync storms).
    pub fn enqueue_collection(&self, req: DownloadCollectionRequest) -> CoreResult<()> {
        if req.id.trim().is_empty() {
            return Err(CoreError::Other("collection id cannot be empty".into()));
        }

        // Deduplicate tracks while preserving playlist/album order.
        let mut seen_ids = HashSet::new();
        let mut unique_tracks = Vec::with_capacity(req.tracks.len());
        for track in req.tracks {
            if !track.video_id.trim().is_empty() && seen_ids.insert(track.video_id.clone()) {
                unique_tracks.push(track);
            }
        }

        if unique_tracks.is_empty() {
            return Ok(());
        }

        let now = now_ms();
        let track_ids: Vec<String> = unique_tracks.iter().map(|t| t.video_id.clone()).collect();
        let collection_to_persist: DownloadedCollection;
        let mut tracks_to_persist: Vec<DownloadedTrack> = Vec::new();
        let mut should_pump = false;

        {
            let mut state = self.lock_state();
            let dir = state.directory.clone();

            let added_at_ms = state
                .collections
                .get(&req.id)
                .map(|c| c.added_at_ms)
                .unwrap_or(now);

            let collection = DownloadedCollection {
                id: req.id.clone(),
                playlist_id: req.playlist_id,
                kind: req.kind,
                title: req.title,
                subtitle: req.subtitle,
                cover: req.thumb_url,
                track_ids,
                added_at_ms,
                updated_at_ms: now,
            };
            collection_to_persist = collection.clone();
            state.collections.insert(req.id.clone(), collection);

            for track_req in unique_tracks {
                let vid = track_req.video_id.clone();
                let already_on_disk = state
                    .tracks
                    .get(&vid)
                    .is_some_and(|t| resolve_stored_path(&dir, &t.file).is_file());

                if already_on_disk {
                    if let Some(existing) = state.tracks.get_mut(&vid)
                        && add_unique_ref(&mut existing.collection_ids, &req.id)
                    {
                        tracks_to_persist.push(existing.clone());
                    }
                    continue;
                }

                let mut inherited_refs = HashSet::new();
                if let Some(stale) = state.tracks.remove(&vid) {
                    for cid in stale.collection_ids {
                        inherited_refs.insert(cid);
                    }
                }
                inherited_refs.insert(req.id.clone());

                if let Some(job) = state.jobs.iter_mut().find(|j| j.request.video_id == vid) {
                    job.pending_refs.extend(inherited_refs);
                    if job.collection_id.is_none() {
                        job.collection_id = Some(req.id.clone());
                    }
                    if job.status == DownloadJobStatus::Failed {
                        job.status = DownloadJobStatus::Queued;
                        job.progress = 0;
                        job.speed = None;
                        job.error = None;
                        should_pump = true;
                    }
                } else {
                    state.jobs.push(InternalJob {
                        request: track_req,
                        collection_id: Some(req.id.clone()),
                        pending_refs: inherited_refs,
                        status: DownloadJobStatus::Queued,
                        progress: 0,
                        speed: None,
                        error: None,
                        generation: 0,
                    });
                    should_pump = true;
                }
            }

            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        // Batch-persist collection metadata and any updated track references once.
        self.persist_upsert_collection(&collection_to_persist)?;
        if !tracks_to_persist.is_empty() {
            self.persist_upsert_tracks(&tracks_to_persist)?;
        }

        if should_pump {
            self.pump_queue();
        }

        Ok(())
    }

    /// Cancels a single track's queued, active, or failed job.
    ///
    /// Always removes the job from the queue BEFORE aborting any active task so a
    /// finishing or aborted worker cannot pump a cancelled job.
    pub fn cancel_track(&self, video_id: &str) {
        let handle_to_abort: Option<AbortHandle>;
        let pruned_collections: Vec<String>;

        {
            let mut state = self.lock_state();
            // Remove from queue first.
            state.jobs.retain(|j| j.request.video_id != video_id);
            handle_to_abort = state.active_handles.remove(video_id);
            state.active_generations.remove(video_id);
            pruned_collections = prune_ghost_collections(&mut state);
            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        if let Some(handle) = handle_to_abort {
            handle.abort();
        }

        for cid in pruned_collections {
            if let Err(err) = self.persist_delete_collection(&cid) {
                tracing::warn!("failed to delete pruned collection {cid}: {err}");
            }
        }

        self.pump_queue();
    }

    /// Cancels all queued/active jobs belonging exclusively to `collection_id`.
    ///
    /// Jobs also referenced by another collection or standalone download are retained
    /// with `collection_id` detached. Always removes cancelled queued jobs BEFORE
    /// aborting active tasks.
    pub fn cancel_collection(&self, collection_id: &str) {
        let handles_to_abort: Vec<AbortHandle>;
        let pruned_collections: Vec<String>;

        {
            let mut state = self.lock_state();
            let removed_vids = detach_collection_from_jobs(&mut state.jobs, collection_id);

            let mut aborts = Vec::new();
            for vid in &removed_vids {
                if let Some(handle) = state.active_handles.remove(vid) {
                    aborts.push(handle);
                }
                state.active_generations.remove(vid);
            }
            handles_to_abort = aborts;

            pruned_collections = prune_ghost_collections(&mut state);
            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        for handle in handles_to_abort {
            handle.abort();
        }

        for cid in pruned_collections {
            if let Err(err) = self.persist_delete_collection(&cid) {
                tracing::warn!("failed to delete pruned collection {cid}: {err}");
            }
        }

        self.pump_queue();
    }

    /// Cancels all queued and downloading jobs.
    ///
    /// Always clears queued jobs BEFORE aborting active tasks.
    pub fn cancel_all(&self) {
        let handles_to_abort: Vec<AbortHandle>;
        let pruned_collections: Vec<String>;

        {
            let mut state = self.lock_state();
            // Remove all queued & active jobs before aborting handles.
            state.jobs.retain(|j| j.status == DownloadJobStatus::Failed);
            handles_to_abort = state.active_handles.drain().map(|(_, h)| h).collect();
            state.active_generations.clear();
            pruned_collections = prune_ghost_collections(&mut state);
            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        for handle in handles_to_abort {
            handle.abort();
        }

        for cid in pruned_collections {
            if let Err(err) = self.persist_delete_collection(&cid) {
                tracing::warn!("failed to delete pruned collection {cid}: {err}");
            }
        }
    }

    /// Pauses downloading: stops starting new jobs and returns currently active jobs
    /// to `Queued` after aborting their in-flight transfers.
    pub fn pause(&self) {
        let handles_to_abort: Vec<AbortHandle>;

        {
            let mut state = self.lock_state();
            state.paused = true;

            for job in &mut state.jobs {
                if job.status == DownloadJobStatus::Downloading {
                    job.status = DownloadJobStatus::Queued;
                    job.progress = 0;
                    job.speed = None;
                    job.error = None;
                    job.generation = 0;
                }
            }

            handles_to_abort = state.active_handles.drain().map(|(_, h)| h).collect();
            state.active_generations.clear();
            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        for handle in handles_to_abort {
            handle.abort();
        }
    }

    /// Resumes downloading queued jobs.
    pub fn resume(&self) {
        {
            let mut state = self.lock_state();
            if !state.paused {
                return;
            }
            state.paused = false;
            self.publish_snapshot(&state);
        }

        self.pump_queue();
    }

    /// Re-queues all failed jobs and starts downloading if not paused.
    pub fn retry_failed(&self) {
        self.retry_those(|_| true);
    }

    /// The same for one song.
    pub fn retry(&self, video_id: &str) {
        self.retry_those(|id| id == video_id);
    }

    fn retry_those(&self, is_meant: impl Fn(&str) -> bool) {
        let mut any_retried = false;

        {
            let mut state = self.lock_state();
            for job in &mut state.jobs {
                if job.status == DownloadJobStatus::Failed && is_meant(&job.request.video_id) {
                    job.status = DownloadJobStatus::Queued;
                    job.progress = 0;
                    job.speed = None;
                    job.error = None;
                    any_retried = true;
                }
            }
            if any_retried {
                recompute_active_collections(&mut state);
                self.publish_snapshot(&state);
            }
        }

        if any_retried {
            self.pump_queue();
        }
    }

    /// Removes all failed jobs from the queue and prunes any resulting ghost collections.
    pub fn clear_failed(&self) {
        let pruned_collections: Vec<String>;

        {
            let mut state = self.lock_state();
            let before = state.jobs.len();
            state.jobs.retain(|j| j.status != DownloadJobStatus::Failed);
            pruned_collections = prune_ghost_collections(&mut state);
            if state.jobs.len() != before || !pruned_collections.is_empty() {
                recompute_active_collections(&mut state);
                self.publish_snapshot(&state);
            }
        }

        for cid in pruned_collections {
            if let Err(err) = self.persist_delete_collection(&cid) {
                tracing::warn!("failed to delete pruned collection {cid}: {err}");
            }
        }
    }

    /// Changes the target directory for future downloads.
    ///
    /// Existing tracks that used relative paths in the previous directory have their stored
    /// paths anchored to their existing on-disk locations so playback continues seamlessly.
    pub async fn set_directory(&self, new_dir: impl Into<PathBuf>) -> CoreResult<()> {
        let new_dir = new_dir.into();
        tokio::fs::create_dir_all(&new_dir).await?;

        let mut updated_tracks: Vec<DownloadedTrack> = Vec::new();

        {
            let mut state = self.lock_state();
            if state.directory == new_dir {
                return Ok(());
            }
            let old_dir = state.directory.clone();

            for track in state.tracks.values_mut() {
                let mut changed = false;

                if !Path::new(&track.file).is_absolute() {
                    let old_file = old_dir.join(&track.file);
                    let new_file = new_dir.join(&track.file);
                    if old_file.is_file() && !new_file.is_file() {
                        track.file = old_file.to_string_lossy().into_owned();
                        changed = true;
                    }
                }

                if let Some(cover) = &track.cover
                    && !is_remote_url(cover)
                    && !Path::new(cover).is_absolute()
                {
                    let old_cover = old_dir.join(cover);
                    let new_cover = new_dir.join(cover);
                    if old_cover.is_file() && !new_cover.is_file() {
                        track.cover = Some(old_cover.to_string_lossy().into_owned());
                        changed = true;
                    }
                }

                if changed {
                    updated_tracks.push(track.clone());
                }
            }

            state.directory = new_dir;
            self.publish_snapshot(&state);
        }

        if !updated_tracks.is_empty() {
            self.persist_upsert_tracks(&updated_tracks)?;
        }

        Ok(())
    }

    /// Removes a downloaded collection, cancelling any active/queued jobs for it first.
    ///
    /// Detaches `collection_id` from every track's `collection_ids` and deletes a track's
    /// audio file and cover from disk ONLY when no other collection and no standalone
    /// reference still owns that track.
    pub async fn remove_collection(&self, collection_id: &str) -> CoreResult<()> {
        self.remove_collection_inner(collection_id, true).await?;
        Ok(())
    }

    /// Removes a collection only if it currently has no queued or active download jobs.
    ///
    /// Returns `Ok(false)` without mutating state if any track of this collection is
    /// actively queued or downloading.
    pub async fn remove_collection_if_idle(&self, collection_id: &str) -> CoreResult<bool> {
        self.remove_collection_inner(collection_id, false).await
    }

    async fn remove_collection_inner(
        &self,
        collection_id: &str,
        cancel_active: bool,
    ) -> CoreResult<bool> {
        let handles_to_abort: Vec<AbortHandle>;
        let mut tracks_to_delete: Vec<(String, PathBuf, Option<PathBuf>)> = Vec::new();
        let mut tracks_to_update: Vec<DownloadedTrack> = Vec::new();
        let removed_collection: bool;

        {
            let mut state = self.lock_state();
            if !cancel_active && state.active_collections.contains(collection_id) {
                return Ok(false);
            }

            // Cancel jobs belonging exclusively to this collection BEFORE aborting tasks.
            let removed_vids = detach_collection_from_jobs(&mut state.jobs, collection_id);
            let mut aborts = Vec::new();
            for vid in &removed_vids {
                if let Some(handle) = state.active_handles.remove(vid) {
                    aborts.push(handle);
                }
                state.active_generations.remove(vid);
            }
            handles_to_abort = aborts;

            removed_collection = state.collections.remove(collection_id).is_some();

            let dir = state.directory.clone();
            let track_keys: Vec<String> = state.tracks.keys().cloned().collect();
            for vid in track_keys {
                let mut should_delete = false;
                let mut updated: Option<DownloadedTrack> = None;

                if let Some(track) = state.tracks.get_mut(&vid) {
                    let before = track.collection_ids.len();
                    dedup_and_remove_ref(&mut track.collection_ids, collection_id);
                    if track.collection_ids.len() != before {
                        if track.collection_ids.is_empty() {
                            should_delete = true;
                        } else {
                            updated = Some(track.clone());
                        }
                    }
                }

                if should_delete {
                    if let Some(track) = state.tracks.remove(&vid) {
                        let audio_path = resolve_stored_path(&dir, &track.file);
                        let cover_path = track
                            .cover
                            .as_deref()
                            .filter(|c| !is_remote_url(c))
                            .map(|c| resolve_stored_path(&dir, c));
                        tracks_to_delete.push((vid, audio_path, cover_path));
                    }
                } else if let Some(track) = updated {
                    tracks_to_update.push(track);
                }
            }

            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        // Abort active tasks after queue removal so no cancelled job can be pumped.
        for handle in handles_to_abort {
            handle.abort();
        }
        tokio::task::yield_now().await;

        // Delete unreferenced files from disk.
        for (_, audio_path, cover_path) in &tracks_to_delete {
            remove_file_if_exists(audio_path).await;
            if let Some(cover) = cover_path {
                remove_file_if_exists(cover).await;
            }
        }

        // Persist metadata changes.
        if removed_collection {
            self.persist_delete_collection(collection_id)?;
        }
        for (vid, _, _) in &tracks_to_delete {
            self.persist_delete_track(vid)?;
        }
        if !tracks_to_update.is_empty() {
            self.persist_upsert_tracks(&tracks_to_update)?;
        }

        self.pump_queue();
        Ok(true)
    }

    /// Deletes all there is, and gives up what is on its way.
    pub async fn remove_everything(&self) -> CoreResult<()> {
        let collections: Vec<String> = {
            let state = self.lock_state();
            state.collections.keys().cloned().collect()
        };
        for id in collections {
            self.remove_collection(&id).await?;
        }
        let tracks: Vec<String> = {
            let state = self.lock_state();
            let waiting = state.jobs.iter().map(|job| &job.request.video_id);
            state.tracks.keys().chain(waiting).cloned().collect()
        };
        for id in tracks {
            self.remove_track(&id).await?;
        }
        Ok(())
    }

    /// Removes a single track completely: cancels any active/queued job, deletes its audio
    /// and cover files from disk, strips it from all collections, and prunes any ghost
    /// collections that now have 0 downloaded tracks and 0 active jobs.
    pub async fn remove_track(&self, video_id: &str) -> CoreResult<()> {
        let handle_to_abort: Option<AbortHandle>;
        let files_to_delete: Option<(PathBuf, Option<PathBuf>)>;
        let mut collections_to_update: Vec<DownloadedCollection> = Vec::new();
        let pruned_collections: Vec<String>;
        let removed_track: bool;

        {
            let mut state = self.lock_state();
            // Remove from queue before aborting active task.
            state.jobs.retain(|j| j.request.video_id != video_id);
            handle_to_abort = state.active_handles.remove(video_id);
            state.active_generations.remove(video_id);

            let dir = state.directory.clone();
            if let Some(track) = state.tracks.remove(video_id) {
                removed_track = true;
                let audio_path = resolve_stored_path(&dir, &track.file);
                let cover_path = track
                    .cover
                    .as_deref()
                    .filter(|c| !is_remote_url(c))
                    .map(|c| resolve_stored_path(&dir, c));
                files_to_delete = Some((audio_path, cover_path));
            } else {
                removed_track = false;
                files_to_delete = None;
            }

            let now = now_ms();
            let mut touched_collections = HashSet::new();
            for col in state.collections.values_mut() {
                let before = col.track_ids.len();
                col.track_ids.retain(|id| id != video_id);
                if col.track_ids.len() != before {
                    col.updated_at_ms = now;
                    touched_collections.insert(col.id.clone());
                }
            }

            pruned_collections = prune_ghost_collections(&mut state);
            let pruned_set: HashSet<&str> = pruned_collections.iter().map(String::as_str).collect();

            for cid in touched_collections {
                if !pruned_set.contains(cid.as_str())
                    && let Some(col) = state.collections.get(&cid)
                {
                    collections_to_update.push(col.clone());
                }
            }

            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        if let Some(handle) = handle_to_abort {
            handle.abort();
            tokio::task::yield_now().await;
        }

        if let Some((audio_path, cover_path)) = files_to_delete {
            remove_file_if_exists(&audio_path).await;
            if let Some(cover) = cover_path {
                remove_file_if_exists(&cover).await;
            }
        }

        if removed_track {
            self.persist_delete_track(video_id)?;
        }
        for col in &collections_to_update {
            self.persist_upsert_collection(col)?;
        }
        for cid in &pruned_collections {
            self.persist_delete_collection(cid)?;
        }

        self.pump_queue();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Internal Queue Pumping & Chunked Worker Execution
    // -----------------------------------------------------------------------

    fn pump_queue(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let mut state = self.lock_state();
        if state.paused {
            return;
        }

        let mut started_any = false;
        while state.active_handles.len() < state.max_concurrent {
            let Some(next_idx) = state
                .jobs
                .iter()
                .position(|j| j.status == DownloadJobStatus::Queued)
            else {
                break;
            };

            state.next_generation = state.next_generation.wrapping_add(1).max(1);
            let generation = state.next_generation;
            let directory = state.directory.clone();
            let quality = state.quality;

            let job = &mut state.jobs[next_idx];
            job.status = DownloadJobStatus::Downloading;
            job.progress = 0;
            job.speed = None;
            job.error = None;
            job.generation = generation;

            let request = job.request.clone();
            let video_id = request.video_id.clone();

            let manager = self.clone();
            let join_handle = runtime.spawn(async move {
                manager
                    .run_download_task(request, directory, quality, generation)
                    .await;
            });

            state
                .active_handles
                .insert(video_id.clone(), join_handle.abort_handle());
            state.active_generations.insert(video_id, generation);
            started_any = true;
        }

        if started_any {
            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }
    }

    async fn run_download_task(
        self,
        request: DownloadTrackRequest,
        directory: PathBuf,
        quality: DownloadQuality,
        generation: u64,
    ) {
        let video_id = request.video_id.clone();

        // Guard catches unexpected task panics so concurrency slots are never leaked.
        let mut slot_guard = ActiveSlotGuard {
            manager: self.clone(),
            video_id: video_id.clone(),
            generation,
            armed: true,
        };

        match self
            .execute_chunked_download(&request, &directory, quality, generation)
            .await
        {
            Ok(Some(completed)) => {
                slot_guard.disarm();
                self.finish_job_success(completed, generation).await;
            }
            Ok(None) => {
                // Job was cancelled or superseded mid-flight; nothing left to commit.
                slot_guard.disarm();
            }
            Err(err) => {
                slot_guard.disarm();
                self.finish_job_failure(&video_id, generation, &err);
            }
        }
    }

    async fn execute_chunked_download(
        &self,
        request: &DownloadTrackRequest,
        directory: &Path,
        quality: DownloadQuality,
        generation: u64,
    ) -> CoreResult<Option<CompletedDownload>> {
        let video_id = &request.video_id;

        // 1. Resolve stream URL and metadata.
        let resolved = (self.inner.resolver)(video_id.clone(), quality).await?;

        if !self.is_generation_active(video_id, generation) {
            return Ok(None);
        }

        tokio::fs::create_dir_all(directory).await?;

        let ext = resolve_extension(&resolved);
        let filename = safe_filename(&request.title, video_id, &ext);
        let final_path = directory.join(&filename);
        let part_path = make_part_path(&final_path);

        // RAII guard guarantees `.part.<uuid>` is deleted on any error OR task abort.
        let mut part_guard = PartFileGuard::new(part_path.clone());

        // 2. Execute HTTP request and validate status.
        // YouTube sends a song as slowly as it plays unless a range is asked for, even if that is all of it.
        let range = resolved
            .content_length
            .filter(|length| *length > 0)
            .map_or_else(
                || "bytes=0-".to_owned(),
                |length| format!("bytes=0-{}", length - 1),
            );
        let mut req_builder = self
            .inner
            .http
            .get(&resolved.audio_url)
            .header(reqwest::header::RANGE, range);
        for (name, value) in &resolved.headers {
            req_builder = req_builder.header(name.as_str(), value.as_str());
        }

        let response = req_builder.send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(CoreError::Api {
                status: status.as_u16(),
                message: format!(
                    "HTTP {} {}",
                    status.as_u16(),
                    status.canonical_reason().unwrap_or("error")
                ),
            });
        }

        let total_bytes = response.content_length().or(resolved.content_length);
        let mut file = tokio::fs::File::create(&part_path).await?;

        // 3. Stream chunks into temp file, propagating EVERY write_all & flush error.
        let downloaded_bytes = write_stream_to_file(
            response.bytes_stream(),
            &mut file,
            total_bytes,
            PROGRESS_THROTTLE,
            |progress, speed| {
                self.update_job_progress(video_id, generation, progress, speed);
            },
        )
        .await?;

        if downloaded_bytes == 0 {
            return Err(CoreError::Stream("empty audio stream received".into()));
        }

        // Release file handle before atomic rename (required on Windows, good hygiene everywhere).
        drop(file);

        // Check cancellation right before moving `.part` into place.
        if !self.is_generation_active(video_id, generation) {
            return Ok(None);
        }

        tokio::fs::rename(&part_path, &final_path).await?;
        part_guard.disarm();

        // 4. Best-effort local cover art caching (`{dir}/covers/{video_id}`).
        let cover = self
            .cache_cover_art(directory, video_id, request.thumb_url.as_deref())
            .await;

        let size_bytes = tokio::fs::metadata(&final_path)
            .await
            .map(|m| m.len())
            .unwrap_or(downloaded_bytes);

        let format = if resolved.codec.trim().is_empty() {
            ext
        } else {
            resolved.codec.clone()
        };

        Ok(Some(CompletedDownload {
            video_id: video_id.clone(),
            directory: directory.to_path_buf(),
            filename,
            final_path,
            cover,
            size_bytes,
            format,
            bitrate_kbps: resolved.bitrate_kbps,
        }))
    }

    async fn cache_cover_art(
        &self,
        directory: &Path,
        video_id: &str,
        thumb_url: Option<&str>,
    ) -> Option<String> {
        let safe_id = sanitize_identifier(video_id, 64, "track");
        let covers_dir = directory.join("covers");

        // Skip network fetch if cover is already cached locally.
        for ending in ["jpg", "webp", "png"] {
            let rel_path = format!("covers/{safe_id}.{ending}");
            if tokio::fs::metadata(directory.join(&rel_path))
                .await
                .is_ok_and(|m| m.is_file() && m.len() > 0)
            {
                return Some(rel_path);
            }
        }

        let url = thumb_url?.trim();
        if url.is_empty() {
            return None;
        }

        if let Err(err) = tokio::fs::create_dir_all(&covers_dir).await {
            tracing::debug!("failed to create covers dir: {err}");
            return None;
        }

        let response = match tokio::time::timeout(
            COVER_FETCH_TIMEOUT,
            self.inner.http.get(url).send(),
        )
        .await
        {
            Ok(Ok(resp)) if resp.status().is_success() => resp,
            Ok(Ok(resp)) => {
                tracing::debug!(
                    "cover fetch for {video_id} returned HTTP {}",
                    resp.status().as_u16()
                );
                return None;
            }
            Ok(Err(err)) => {
                tracing::debug!("cover fetch for {video_id} failed: {err}");
                return None;
            }
            Err(_) => {
                tracing::debug!("cover fetch for {video_id} timed out");
                return None;
            }
        };

        let bytes = match tokio::time::timeout(COVER_FETCH_TIMEOUT, response.bytes()).await {
            Ok(Ok(b)) if !b.is_empty() => b,
            _ => return None,
        };

        let rel_path = format!("covers/{safe_id}.{}", picture_ending(&bytes));
        let cover_path = directory.join(&rel_path);
        let part_path = make_part_path(&cover_path);
        let mut part_guard = PartFileGuard::new(part_path.clone());

        let write_res: CoreResult<()> = async {
            let mut file = tokio::fs::File::create(&part_path).await?;
            file.write_all(&bytes).await?;
            file.flush().await?;
            drop(file);
            tokio::fs::rename(&part_path, &cover_path).await?;
            Ok(())
        }
        .await;

        match write_res {
            Ok(()) => {
                part_guard.disarm();
                Some(rel_path)
            }
            Err(err) => {
                tracing::debug!("failed to cache cover art for {video_id}: {err}");
                None
            }
        }
    }

    async fn finish_job_success(&self, completed: CompletedDownload, generation: u64) {
        let mut track_to_persist: Option<DownloadedTrack> = None;
        let mut collections_to_persist: Vec<DownloadedCollection> = Vec::new();
        let mut orphan_to_cleanup: Option<PathBuf> = None;

        {
            let mut state = self.lock_state();
            if state.active_generations.get(&completed.video_id) != Some(&generation) {
                // Job was cancelled/superseded during finalization; clean up orphaned file
                // only if no completed record owns this track.
                if !state.tracks.contains_key(&completed.video_id) {
                    orphan_to_cleanup = Some(completed.final_path);
                }
            } else {
                state.active_handles.remove(&completed.video_id);
                state.active_generations.remove(&completed.video_id);

                let removed_job = state
                    .jobs
                    .iter()
                    .position(|j| {
                        j.request.video_id == completed.video_id && j.generation == generation
                    })
                    .map(|idx| state.jobs.remove(idx));

                if let Some(job) = removed_job {
                    let mut ref_set: HashSet<String> = job.pending_refs;
                    if let Some(existing) = state.tracks.get(&completed.video_id) {
                        for cid in &existing.collection_ids {
                            ref_set.insert(cid.clone());
                        }
                    }
                    if ref_set.is_empty() {
                        ref_set.insert(STANDALONE_COLLECTION_ID.to_string());
                    }
                    let mut collection_ids: Vec<String> = ref_set.into_iter().collect();
                    collection_ids.sort();

                    // If the manager directory changed while this task was running, anchor
                    // stored file & cover paths so they remain resolvable.
                    let dir_changed = state.directory != completed.directory;
                    let stored_file = if !dir_changed
                        && state.directory.join(&completed.filename) == completed.final_path
                    {
                        completed.filename
                    } else {
                        completed.final_path.to_string_lossy().into_owned()
                    };
                    let stored_cover = completed.cover.map(|c| {
                        if dir_changed && !is_remote_url(&c) && !Path::new(&c).is_absolute() {
                            completed.directory.join(c).to_string_lossy().into_owned()
                        } else {
                            c
                        }
                    });

                    let now = now_ms();
                    let track = DownloadedTrack {
                        video_id: completed.video_id.clone(),
                        title: job.request.title,
                        artists: job.request.artists,
                        album: job.request.album,
                        duration_seconds: job.request.duration_seconds,
                        duration_text: job.request.duration_text,
                        file: stored_file,
                        cover: stored_cover,
                        size_bytes: completed.size_bytes,
                        format: completed.format,
                        bitrate_kbps: completed.bitrate_kbps,
                        added_at_ms: now,
                        collection_ids: collection_ids.clone(),
                    };

                    state
                        .tracks
                        .insert(completed.video_id.clone(), track.clone());
                    track_to_persist = Some(track);

                    for cid in &collection_ids {
                        if cid == STANDALONE_COLLECTION_ID {
                            continue;
                        }
                        if let Some(col) = state.collections.get_mut(cid)
                            && !col.track_ids.iter().any(|id| id == &completed.video_id)
                        {
                            col.track_ids.push(completed.video_id.clone());
                            col.updated_at_ms = now;
                            collections_to_persist.push(col.clone());
                        }
                    }

                    recompute_active_collections(&mut state);
                    self.publish_snapshot(&state);
                }
            }
        }

        if let Some(orphan) = orphan_to_cleanup {
            remove_file_if_exists(&orphan).await;
            return;
        }

        if let Some(track) = track_to_persist
            && let Err(err) = self.persist_upsert_track(&track)
        {
            tracing::warn!(
                "failed to persist downloaded track {}: {err}",
                track.video_id
            );
        }

        for col in collections_to_persist {
            if let Err(err) = self.persist_upsert_collection(&col) {
                tracing::warn!("failed to persist updated collection {}: {err}", col.id);
            }
        }

        self.pump_queue();
    }

    fn finish_job_failure(&self, video_id: &str, generation: u64, err: &CoreError) {
        let friendly = humanize_download_error(&err.to_string());

        {
            let mut state = self.lock_state();
            if state.active_generations.get(video_id) != Some(&generation) {
                return;
            }

            state.active_handles.remove(video_id);
            state.active_generations.remove(video_id);

            if let Some(job) = state
                .jobs
                .iter_mut()
                .find(|j| j.request.video_id == video_id && j.generation == generation)
            {
                job.status = DownloadJobStatus::Failed;
                job.speed = None;
                job.error = Some(friendly);
            }

            recompute_active_collections(&mut state);
            self.publish_snapshot(&state);
        }

        self.pump_queue();
    }

    fn update_job_progress(
        &self,
        video_id: &str,
        generation: u64,
        progress: u8,
        speed: Option<String>,
    ) {
        let mut state = self.lock_state();
        if state.active_generations.get(video_id) != Some(&generation) {
            return;
        }
        if let Some(job) = state
            .jobs
            .iter_mut()
            .find(|j| j.request.video_id == video_id && j.generation == generation)
        {
            job.progress = progress.min(99);
            job.speed = speed;
            self.publish_snapshot(&state);
        }
    }

    fn is_generation_active(&self, video_id: &str, generation: u64) -> bool {
        self.lock_state().active_generations.get(video_id) == Some(&generation)
    }

    fn locate_engine_binary(&self) -> PathBuf {
        let exe_name = if cfg!(windows) {
            "yt-dlp.exe"
        } else {
            "yt-dlp"
        };
        if let Some(bin_dir) = &self.inner.bin_dir {
            let candidate = bin_dir.join(exe_name);
            if candidate.is_file() {
                return candidate;
            }
        }
        PathBuf::from(exe_name)
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, ManagerState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn publish_snapshot(&self, state: &ManagerState) {
        let snapshot = build_snapshot(state);
        self.inner.tx.send_replace(snapshot);
    }

    fn persist_upsert_track(&self, track: &DownloadedTrack) -> CoreResult<()> {
        let Some(store) = &self.inner.persistence else {
            return Ok(());
        };
        let _guard = self
            .inner
            .persist_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.upsert_track(track)
    }

    fn persist_upsert_tracks(&self, tracks: &[DownloadedTrack]) -> CoreResult<()> {
        let Some(store) = &self.inner.persistence else {
            return Ok(());
        };
        let _guard = self
            .inner
            .persist_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.upsert_tracks(tracks)
    }

    fn persist_delete_track(&self, video_id: &str) -> CoreResult<()> {
        let Some(store) = &self.inner.persistence else {
            return Ok(());
        };
        let _guard = self
            .inner
            .persist_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.delete_track(video_id)
    }

    fn persist_upsert_collection(&self, collection: &DownloadedCollection) -> CoreResult<()> {
        let Some(store) = &self.inner.persistence else {
            return Ok(());
        };
        let _guard = self
            .inner
            .persist_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.upsert_collection(collection)
    }

    fn persist_delete_collection(&self, collection_id: &str) -> CoreResult<()> {
        let Some(store) = &self.inner.persistence else {
            return Ok(());
        };
        let _guard = self
            .inner
            .persist_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.delete_collection(collection_id)
    }
}

// ---------------------------------------------------------------------------
// Chunked Streaming & RAII Cleanup Helpers
// ---------------------------------------------------------------------------

struct CompletedDownload {
    video_id: String,
    directory: PathBuf,
    filename: String,
    final_path: PathBuf,
    cover: Option<String>,
    size_bytes: u64,
    format: String,
    bitrate_kbps: Option<u32>,
}

/// RAII guard that removes a temporary `.part.<uuid>` file on error or task cancellation.
struct PartFileGuard {
    path: PathBuf,
    armed: bool,
}

impl PartFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// RAII guard that frees a worker slot if a download task terminates unexpectedly (e.g. panic).
struct ActiveSlotGuard {
    manager: DownloadManager,
    video_id: String,
    generation: u64,
    armed: bool,
}

impl ActiveSlotGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ActiveSlotGuard {
    fn drop(&mut self) {
        if self.armed {
            let err = CoreError::Other("download task interrupted".into());
            self.manager
                .finish_job_failure(&self.video_id, self.generation, &err);
        }
    }
}

/// Streams chunks into an [`AsyncWrite`] sink, strictly checking and propagating every
/// `write_all` and `flush` error while emitting throttled progress and speed updates.
async fn write_stream_to_file<S, B, E, W, F>(
    mut stream: S,
    writer: &mut W,
    total_bytes: Option<u64>,
    throttle: Duration,
    mut on_progress: F,
) -> CoreResult<u64>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: Into<CoreError>,
    W: AsyncWrite + Unpin,
    F: FnMut(u8, Option<String>),
{
    let mut downloaded: u64 = 0;
    let started_at = Instant::now();
    let mut last_emit: Option<Instant> = None;
    let mut last_sample_time = started_at;
    let mut last_sample_bytes: u64 = 0;
    let mut smoothed_bps: f64 = 0.0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(Into::into)?;
        let bytes = chunk.as_ref();
        if bytes.is_empty() {
            continue;
        }

        // Propagate every write error (including ENOSPC / disk full).
        writer.write_all(bytes).await?;
        downloaded = downloaded.saturating_add(bytes.len() as u64);

        let now = Instant::now();
        let should_emit = last_emit.is_none_or(|prev| now.duration_since(prev) >= throttle);
        if should_emit {
            let dt = now.duration_since(last_sample_time).as_secs_f64();
            if dt > 0.005 {
                let delta_bytes = downloaded.saturating_sub(last_sample_bytes) as f64;
                let instant_bps = delta_bytes / dt;
                smoothed_bps = if smoothed_bps <= 0.0 {
                    instant_bps
                } else {
                    0.35 * instant_bps + 0.65 * smoothed_bps
                };
                last_sample_time = now;
                last_sample_bytes = downloaded;
            }

            let progress = compute_progress_pct(downloaded, total_bytes);
            let speed = format_speed(smoothed_bps);
            on_progress(progress, speed);
            last_emit = Some(now);
        }
    }

    // Propagate flush error so buffered I/O failures are never silently dropped.
    writer.flush().await?;
    Ok(downloaded)
}

/// Formats a download throughput in bytes/second as a concise human-readable string
/// (e.g. `"2.4 MB/s"`).
pub fn format_speed(bytes_per_sec: f64) -> Option<String> {
    if !bytes_per_sec.is_finite() || bytes_per_sec < 1.0 {
        return None;
    }
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    if bytes_per_sec < KB {
        Some(format!("{bytes_per_sec:.0} B/s"))
    } else if bytes_per_sec < MB {
        Some(format!("{:.1} KB/s", bytes_per_sec / KB))
    } else if bytes_per_sec < GB {
        Some(format!("{:.1} MB/s", bytes_per_sec / MB))
    } else {
        Some(format!("{:.2} GB/s", bytes_per_sec / GB))
    }
}

fn compute_progress_pct(downloaded: u64, total_bytes: Option<u64>) -> u8 {
    match total_bytes {
        Some(total) if total > 0 => (((downloaded as f64) / (total as f64)) * 100.0)
            .floor()
            .clamp(0.0, 99.0) as u8,
        _ => 0,
    }
}

fn make_part_path(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(format!(".part.{}", Uuid::new_v4()));
    PathBuf::from(os)
}

fn resolve_extension(resolved: &ResolvedStream) -> String {
    let ext = sanitize_extension(&resolved.ext, 16, "");
    if !ext.is_empty() {
        return ext;
    }
    let mime = resolved.mime_type.to_ascii_lowercase();
    if mime.contains("webm") {
        "webm".to_string()
    } else if mime.contains("ogg") || mime.contains("opus") {
        "opus".to_string()
    } else if mime.contains("mpeg") || mime.contains("mp3") {
        "mp3".to_string()
    } else if mime.contains("flac") {
        "flac".to_string()
    } else {
        "m4a".to_string()
    }
}

fn resolve_stored_path(base_dir: &Path, stored: &str) -> PathBuf {
    let p = Path::new(stored);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base_dir.join(p)
    }
}

/// Pictures are read by the ending of their file, and not all that YouTube sends are JPEG.
fn picture_ending(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"RIFF") {
        "webp"
    } else if bytes.starts_with(b"\x89PNG") {
        "png"
    } else {
        "jpg"
    }
}

fn is_remote_url(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

async fn remove_file_if_exists(path: &Path) {
    if let Err(err) = tokio::fs::remove_file(path).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("failed to remove file {}: {err}", path.display());
    }
}

// ---------------------------------------------------------------------------
// State Maintenance Helpers
// ---------------------------------------------------------------------------

fn build_snapshot(state: &ManagerState) -> DownloadSnapshot {
    let total_bytes = state.tracks.values().map(|t| t.size_bytes).sum();
    DownloadSnapshot {
        tracks: state.tracks.clone(),
        collections: state.collections.clone(),
        jobs: state.jobs.iter().map(InternalJob::to_public).collect(),
        paused: state.paused,
        directory: state.directory.to_string_lossy().into_owned(),
        total_bytes,
        engine_status: state.engine_status,
        engine_version: state.engine_version.clone(),
    }
}

fn recompute_active_collections(state: &mut ManagerState) {
    state.active_collections.clear();
    for job in &state.jobs {
        if matches!(
            job.status,
            DownloadJobStatus::Queued | DownloadJobStatus::Downloading
        ) {
            if let Some(cid) = &job.collection_id
                && cid != STANDALONE_COLLECTION_ID
            {
                state.active_collections.insert(cid.clone());
            }
            for cid in &job.pending_refs {
                if cid != STANDALONE_COLLECTION_ID {
                    state.active_collections.insert(cid.clone());
                }
            }
        }
    }
}

/// Detaches `collection_id` from all jobs, removing jobs that have no remaining owners
/// and returning their `video_id`s.
fn detach_collection_from_jobs(jobs: &mut Vec<InternalJob>, collection_id: &str) -> Vec<String> {
    let mut removed_vids = Vec::new();
    jobs.retain_mut(|job| {
        let matched_primary = job.collection_id.as_deref() == Some(collection_id);
        let matched_ref = job.pending_refs.remove(collection_id);
        if !matched_primary && !matched_ref {
            return true;
        }
        if job.pending_refs.is_empty() {
            removed_vids.push(job.request.video_id.clone());
            return false;
        }
        if matched_primary {
            job.collection_id = job
                .pending_refs
                .iter()
                .find(|cid| cid.as_str() != STANDALONE_COLLECTION_ID)
                .cloned();
        }
        true
    });
    removed_vids
}

/// Removes collections that have 0 downloaded tracks and 0 active (`Queued` or `Downloading`) jobs.
fn prune_ghost_collections(state: &mut ManagerState) -> Vec<String> {
    let mut pruned = Vec::new();
    let all_ids: Vec<String> = state.collections.keys().cloned().collect();

    for cid in all_ids {
        let has_downloaded = state
            .collections
            .get(&cid)
            .is_some_and(|c| c.track_ids.iter().any(|tid| state.tracks.contains_key(tid)));

        let has_active_job = state.jobs.iter().any(|job| {
            matches!(
                job.status,
                DownloadJobStatus::Queued | DownloadJobStatus::Downloading
            ) && (job.collection_id.as_deref() == Some(cid.as_str())
                || job.pending_refs.contains(&cid))
        });

        if !has_downloaded && !has_active_job {
            state.collections.remove(&cid);
            pruned.push(cid);
        }
    }

    if !pruned.is_empty() {
        let pruned_set: HashSet<&str> = pruned.iter().map(String::as_str).collect();
        state.jobs.retain_mut(|job| {
            job.pending_refs
                .retain(|r| !pruned_set.contains(r.as_str()));
            if job
                .collection_id
                .as_deref()
                .is_some_and(|c| pruned_set.contains(c))
            {
                job.collection_id = job
                    .pending_refs
                    .iter()
                    .find(|r| r.as_str() != STANDALONE_COLLECTION_ID)
                    .cloned();
            }
            !job.pending_refs.is_empty()
        });
    }

    pruned
}

fn add_unique_ref(ids: &mut Vec<String>, target: &str) -> bool {
    let mut set: HashSet<String> = ids.drain(..).collect();
    let inserted = set.insert(target.to_string());
    let mut deduped: Vec<String> = set.into_iter().collect();
    deduped.sort();
    *ids = deduped;
    inserted
}

fn dedup_and_remove_ref(ids: &mut Vec<String>, target: &str) {
    let mut set: HashSet<String> = ids.drain(..).collect();
    set.remove(target);
    let mut deduped: Vec<String> = set.into_iter().collect();
    deduped.sort();
    *ids = deduped;
}

fn normalize_hydrated_refs(
    tracks: &mut HashMap<String, DownloadedTrack>,
    collections: &HashMap<String, DownloadedCollection>,
) {
    let mut col_membership: HashMap<&str, Vec<&str>> = HashMap::new();
    for col in collections.values() {
        for tid in &col.track_ids {
            col_membership
                .entry(tid.as_str())
                .or_default()
                .push(col.id.as_str());
        }
    }

    for track in tracks.values_mut() {
        let mut set: HashSet<String> = track.collection_ids.drain(..).collect();
        if let Some(cols) = col_membership.get(track.video_id.as_str()) {
            for cid in cols {
                set.insert((*cid).to_string());
            }
        }
        if set.is_empty() {
            set.insert(STANDALONE_COLLECTION_ID.to_string());
        }
        let mut deduped: Vec<String> = set.into_iter().collect();
        deduped.sort();
        track.collection_ids = deduped;
    }
}

fn format_artists(req: &DownloadTrackRequest) -> String {
    req.artists
        .iter()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ItemKind, Link};
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;
    use tokio::sync::Notify;

    fn sample_track_req(id: &str, title: &str, thumb_url: Option<String>) -> DownloadTrackRequest {
        DownloadTrackRequest {
            video_id: id.to_string(),
            title: title.to_string(),
            artists: vec![Link {
                text: "Test Artist".to_string(),
                browse: None,
            }],
            album: Some(Link {
                text: "Test Album".to_string(),
                browse: None,
            }),
            duration_seconds: 180,
            duration_text: "3:00".to_string(),
            thumb_url,
        }
    }

    fn temp_test_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ytmusic_dl_test_{prefix}_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    /// Lightweight in-memory [`DownloadPersistence`] recording call counts to verify batching.
    #[derive(Default)]
    struct MemoryPersistence {
        tracks: Mutex<HashMap<String, DownloadedTrack>>,
        collections: Mutex<HashMap<String, DownloadedCollection>>,
        upsert_track_calls: AtomicUsize,
        upsert_tracks_batch_calls: AtomicUsize,
        upsert_collection_calls: AtomicUsize,
        delete_collection_calls: AtomicUsize,
        delete_track_calls: AtomicUsize,
    }

    impl DownloadPersistence for MemoryPersistence {
        fn upsert_track(&self, track: &DownloadedTrack) -> CoreResult<()> {
            self.upsert_track_calls.fetch_add(1, Ordering::SeqCst);
            self.tracks
                .lock()
                .unwrap()
                .insert(track.video_id.clone(), track.clone());
            Ok(())
        }

        fn upsert_tracks(&self, tracks: &[DownloadedTrack]) -> CoreResult<()> {
            self.upsert_tracks_batch_calls
                .fetch_add(1, Ordering::SeqCst);
            let mut guard = self.tracks.lock().unwrap();
            for t in tracks {
                guard.insert(t.video_id.clone(), t.clone());
            }
            Ok(())
        }

        fn delete_track(&self, video_id: &str) -> CoreResult<()> {
            self.delete_track_calls.fetch_add(1, Ordering::SeqCst);
            self.tracks.lock().unwrap().remove(video_id);
            Ok(())
        }

        fn upsert_collection(&self, collection: &DownloadedCollection) -> CoreResult<()> {
            self.upsert_collection_calls.fetch_add(1, Ordering::SeqCst);
            self.collections
                .lock()
                .unwrap()
                .insert(collection.id.clone(), collection.clone());
            Ok(())
        }

        fn delete_collection(&self, collection_id: &str) -> CoreResult<()> {
            self.delete_collection_calls.fetch_add(1, Ordering::SeqCst);
            self.collections.lock().unwrap().remove(collection_id);
            Ok(())
        }

        fn load_tracks(&self) -> CoreResult<Vec<DownloadedTrack>> {
            Ok(self.tracks.lock().unwrap().values().cloned().collect())
        }

        fn load_collections(&self) -> CoreResult<Vec<DownloadedCollection>> {
            Ok(self.collections.lock().unwrap().values().cloned().collect())
        }
    }

    /// Minimal local HTTP server serving canned responses per path (works offline).
    async fn spawn_mock_http_server(
        routes: HashMap<String, (u16, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test server");
        let addr = listener.local_addr().unwrap();
        let routes = Arc::new(routes);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let routes = Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");

                    let (status, body) = routes
                        .get(path)
                        .cloned()
                        .unwrap_or((404, b"not found".to_vec()));

                    let reason = match status {
                        200 => "OK",
                        403 => "Forbidden",
                        429 => "Too Many Requests",
                        _ => "Not Found",
                    };
                    let header = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    // Write in multiple small chunks to exercise chunked streaming.
                    for chunk in body.chunks(1024) {
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                    }
                    let _ = socket.flush().await;
                });
            }
        });

        (format!("http://{addr}"), handle)
    }

    async fn wait_for_snapshot<F>(
        manager: &DownloadManager,
        timeout: Duration,
        mut predicate: F,
    ) -> DownloadSnapshot
    where
        F: FnMut(&DownloadSnapshot) -> bool,
    {
        let mut rx = manager.subscribe();
        let current = rx.borrow().clone();
        if predicate(&current) {
            return current;
        }
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                changed = rx.changed() => {
                    if changed.is_err() {
                        panic!("download snapshot channel closed");
                    }
                    let snap = rx.borrow().clone();
                    if predicate(&snap) {
                        return snap;
                    }
                }
                () = &mut deadline => {
                    let last = rx.borrow().clone();
                    panic!("timed out waiting for download snapshot condition; last state: {last:?}");
                }
            }
        }
    }

    #[test]
    fn safe_filename_handles_multibyte_utf8_and_byte_limit() {
        // Each CJK char is 3 bytes and each emoji is 4 bytes -> well over 250 bytes total.
        let long_title = "日本語の美しいメロディー🎵🔥✨".repeat(12);
        assert!(long_title.len() > 200);

        let name = safe_filename(&long_title, "dQw4w9WgXcQ", "opus");
        assert!(
            name.len() <= MAX_FILENAME_BYTES,
            "filename exceeded {MAX_FILENAME_BYTES} bytes: {} ({name})",
            name.len()
        );
        assert!(name.ends_with(" [dQw4w9WgXcQ].opus"));
        assert!(std::str::from_utf8(name.as_bytes()).is_ok());

        // Pure 4-byte emojis > 200 bytes.
        let emoji_title = "🎧".repeat(80);
        let emoji_name = safe_filename(&emoji_title, "abc123XYZ_-", "m4a");
        assert!(emoji_name.len() <= MAX_FILENAME_BYTES);
        assert!(emoji_name.ends_with(" [abc123XYZ_-].m4a"));
    }

    #[test]
    fn safe_filename_handles_windows_reserved_and_forbidden_chars() {
        for reserved in [
            "CON", "con", "nul", "NUL", "Prn", "aux", "COM1", "com9", "LPT1", "lpt9",
        ] {
            let name = safe_filename(reserved, "vid1", "m4a");
            assert!(
                name.starts_with('_'),
                "expected reserved name {reserved} to be prefixed, got {name}"
            );
            assert!(name.ends_with(" [vid1].m4a"));
            assert!(name.len() <= MAX_FILENAME_BYTES);
        }

        let dotted_reserved = safe_filename("nul.something", "vid2", "mp3");
        assert!(dotted_reserved.starts_with("_nul."));

        let messy = safe_filename("  Hello///World:::*?\"<>|\t\n...   .. ", "id_9", ".FLAC");
        assert_eq!(messy, "Hello World [id_9].flac");

        let only_bad = safe_filename("/**?<>|...", "id_0", "m4a");
        assert_eq!(only_bad, "track [id_0].m4a");
    }

    #[test]
    fn a_cover_is_named_after_what_it_is() {
        assert_eq!(picture_ending(b"RIFF\x24\0\0\0WEBPVP8 "), "webp");
        assert_eq!(picture_ending(b"\x89PNG\r\n\x1a\n"), "png");
        assert_eq!(picture_ending(&[0xFF, 0xD8, 0xFF, 0xE0]), "jpg");
        assert_eq!(picture_ending(&[]), "jpg");
    }

    #[test]
    fn collection_progress_covers_empty_partial_downloading_and_done() {
        let mut snap = DownloadSnapshot::default();

        // Empty track list MUST be None, never Done.
        let empty = collection_progress(&snap, "col_empty", &[]);
        assert_eq!(
            empty,
            CollectionDownloadProgress {
                total: 0,
                done: 0,
                percent: 0,
                state: CollectionDownloadState::None,
            }
        );

        let ids = vec![
            "t1".to_string(),
            "t2".to_string(),
            "t3".to_string(),
            "t4".to_string(),
        ];

        // Nothing downloaded, no jobs -> None.
        let none = collection_progress(&snap, "col1", &ids);
        assert_eq!(none.state, CollectionDownloadState::None);
        assert_eq!(none.done, 0);
        assert_eq!(none.percent, 0);

        snap.collections.insert(
            "col1".to_string(),
            DownloadedCollection {
                id: "col1".to_string(),
                playlist_id: None,
                kind: ItemKind::Playlist,
                title: "Mix".to_string(),
                subtitle: String::new(),
                cover: None,
                track_ids: ids.clone(),
                added_at_ms: 0,
                updated_at_ms: 0,
            },
        );

        // One track done, one downloading at 60%, two queued at 0% -> (100 + 60 + 0 + 0) / 4 = 40%.
        snap.tracks.insert(
            "t1".to_string(),
            DownloadedTrack {
                video_id: "t1".to_string(),
                title: "T1".to_string(),
                artists: vec![],
                album: None,
                duration_seconds: 120,
                duration_text: "2:00".to_string(),
                file: "T1 [t1].m4a".to_string(),
                cover: None,
                size_bytes: 1000,
                format: "aac".to_string(),
                bitrate_kbps: Some(128),
                added_at_ms: 0,
                collection_ids: vec!["col1".to_string()],
            },
        );
        snap.jobs.push(DownloadJob {
            video_id: "t2".to_string(),
            title: "T2".to_string(),
            artist: "A".to_string(),
            thumb_url: None,
            collection_id: Some("col1".to_string()),
            owners: vec!["col1".to_string()],
            status: DownloadJobStatus::Downloading,
            progress: 60,
            speed: Some("1.5 MB/s".to_string()),
            error: None,
        });
        snap.jobs.push(DownloadJob {
            video_id: "t3".to_string(),
            title: "T3".to_string(),
            artist: "A".to_string(),
            thumb_url: None,
            collection_id: Some("col1".to_string()),
            owners: vec!["col1".to_string()],
            status: DownloadJobStatus::Queued,
            progress: 0,
            speed: None,
            error: None,
        });

        let active = collection_progress(&snap, "col1", &ids);
        assert_eq!(
            active,
            CollectionDownloadProgress {
                total: 4,
                done: 1,
                percent: 40,
                state: CollectionDownloadState::Downloading,
            }
        );

        // No active jobs, 1 of 4 done -> Partial at 25%.
        snap.jobs.clear();
        let partial = collection_progress(&snap, "col1", &ids);
        assert_eq!(
            partial,
            CollectionDownloadProgress {
                total: 4,
                done: 1,
                percent: 25,
                state: CollectionDownloadState::Partial,
            }
        );

        // All 4 tracks downloaded -> Done at 100%.
        for id in ["t2", "t3", "t4"] {
            snap.tracks.insert(
                id.to_string(),
                DownloadedTrack {
                    video_id: id.to_string(),
                    title: id.to_string(),
                    artists: vec![],
                    album: None,
                    duration_seconds: 120,
                    duration_text: "2:00".to_string(),
                    file: format!("{id} [{id}].m4a"),
                    cover: None,
                    size_bytes: 1000,
                    format: "aac".to_string(),
                    bitrate_kbps: Some(128),
                    added_at_ms: 0,
                    collection_ids: vec!["col1".to_string()],
                },
            );
        }
        let done = collection_progress(&snap, "col1", &ids);
        assert_eq!(
            done,
            CollectionDownloadProgress {
                total: 4,
                done: 4,
                percent: 100,
                state: CollectionDownloadState::Done,
            }
        );
    }

    fn shared_list(id: &str, tracks: &[&str]) -> DownloadCollectionRequest {
        DownloadCollectionRequest {
            id: id.to_string(),
            playlist_id: None,
            kind: ItemKind::Playlist,
            title: id.to_string(),
            subtitle: String::new(),
            thumb_url: None,
            tracks: tracks
                .iter()
                .map(|track| sample_track_req(track, track, None))
                .collect(),
        }
    }

    #[tokio::test]
    async fn a_list_that_shares_songs_with_one_being_downloaded_can_be_downloaded_too() {
        let dir = temp_test_dir("shared");
        let resolver: ResolveStreamFn = Arc::new(|_, _| Box::pin(std::future::pending()));
        let manager = DownloadManager::new(dir.clone(), DownloadQuality::Best, resolver, None);
        let ids = |tracks: &[&str]| tracks.iter().map(ToString::to_string).collect::<Vec<_>>();
        let (first, second) = (["a", "b", "both"], ["both", "c"]);
        let state = |id: &str, tracks: &[&str]| {
            collection_progress(&manager.snapshot(), id, &ids(tracks)).state
        };

        manager
            .enqueue_collection(shared_list("first", &first))
            .unwrap();
        assert_eq!(state("first", &first), CollectionDownloadState::Downloading);
        assert_eq!(state("second", &second), CollectionDownloadState::None);

        manager
            .enqueue_collection(shared_list("second", &second))
            .unwrap();
        assert_eq!(
            state("second", &second),
            CollectionDownloadState::Downloading
        );

        // With only the shared song left to load
        manager.cancel_track("c");
        assert_eq!(
            state("second", &second),
            CollectionDownloadState::Downloading
        );

        // A page that has only loaded its first songs still counts all of them
        let whole = collection_progress(&manager.snapshot(), "second", &ids(&["both"]));
        assert_eq!(whole.total, 2);

        // Cancelling one leaves the other alone, and it can be started again
        manager.cancel_collection("second");
        assert_eq!(state("second", &second), CollectionDownloadState::None);
        assert_eq!(state("first", &first), CollectionDownloadState::Downloading);
        assert_eq!(manager.snapshot().jobs.len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn humanize_download_error_maps_all_cases_without_leaking_flags() {
        let fmt_err = humanize_download_error(
            "ERROR: [youtube] dQw4w9WgXcQ: Requested format is not available. Use --list-formats for a list of available formats",
        );
        assert!(!fmt_err.contains("--list-formats"));
        assert!(!fmt_err.contains("ERROR:"));
        assert!(fmt_err.to_ascii_lowercase().contains("format"));

        let auth_err = humanize_download_error(
            "ERROR: Sign in to confirm you're not a bot. Pass --cookies-from-browser chrome or --cookies cookies.txt",
        );
        assert!(!auth_err.contains("--cookies"));
        assert!(auth_err.to_ascii_lowercase().contains("sign in"));

        let private_err =
            humanize_download_error("ERROR: Private video. Sign in if you've been granted access");
        assert!(private_err.to_ascii_lowercase().contains("private"));

        let geo_err = humanize_download_error(
            "ERROR: The uploader has not made this video available in your country",
        );
        assert!(geo_err.to_ascii_lowercase().contains("region"));

        let offline_err = humanize_download_error("offline mode is enabled");
        assert!(offline_err.to_ascii_lowercase().contains("offline"));

        let dns_err = humanize_download_error(
            "error sending request for url (https://example.invalid): dns error: failed to lookup address information",
        );
        assert!(!dns_err.contains("https://"));
        assert!(dns_err.to_ascii_lowercase().contains("network"));

        let timeout_err = humanize_download_error("operation timed out after 30s");
        assert!(timeout_err.to_ascii_lowercase().contains("timed out"));

        let enospc_err =
            humanize_download_error("io error: No space left on device (os error 28) ENOSPC");
        assert!(enospc_err.to_ascii_lowercase().contains("disk space"));

        let forbidden_err = humanize_download_error("yt-dlp: HTTP Error 403: Forbidden");
        assert!(forbidden_err.to_ascii_lowercase().contains("denied"));

        let rate_err = humanize_download_error("HTTP Error 429: Too Many Requests");
        assert!(rate_err.to_ascii_lowercase().contains("too many requests"));

        let cancel_err = humanize_download_error("task cancelled by user");
        assert!(cancel_err.to_ascii_lowercase().contains("cancelled"));

        let missing_bin = humanize_download_error(
            "failed to spawn yt-dlp: No such file or directory (os error 2)",
        );
        assert!(missing_bin.to_ascii_lowercase().contains("download engine"));

        let mystery_trace = humanize_download_error(
            "Traceback (most recent call last):\n  File \"/usr/lib/yt_dlp/__main__.py\", line 19\n  --extractor-args foo",
        );
        assert!(!mystery_trace.contains("Traceback"));
        assert!(!mystery_trace.contains("--extractor-args"));
        assert_eq!(mystery_trace, "Download failed. Please try again.");
    }

    struct FailingWriter {
        fail_on_write: bool,
        fail_on_flush: bool,
    }

    impl AsyncWrite for FailingWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            if self.fail_on_write {
                Poll::Ready(Err(io::Error::other("No space left on device (ENOSPC)")))
            } else {
                Poll::Ready(Ok(buf.len()))
            }
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            if self.fail_on_flush {
                Poll::Ready(Err(io::Error::other("No space left on device (ENOSPC)")))
            } else {
                Poll::Ready(Ok(()))
            }
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn write_stream_propagates_every_write_and_flush_error() {
        let chunks_a: Vec<CoreResult<Vec<u8>>> = vec![Ok(vec![1u8; 64])];
        let mut writer_a = FailingWriter {
            fail_on_write: true,
            fail_on_flush: false,
        };
        let err_a = write_stream_to_file(
            futures_util::stream::iter(chunks_a),
            &mut writer_a,
            Some(64),
            Duration::from_millis(200),
            |_, _| {},
        )
        .await
        .expect_err("write error must propagate");
        assert!(err_a.to_string().contains("ENOSPC"));

        let chunks_b: Vec<CoreResult<Vec<u8>>> = vec![Ok(vec![2u8; 64])];
        let mut writer_b = FailingWriter {
            fail_on_write: false,
            fail_on_flush: true,
        };
        let err_b = write_stream_to_file(
            futures_util::stream::iter(chunks_b),
            &mut writer_b,
            Some(64),
            Duration::from_millis(200),
            |_, _| {},
        )
        .await
        .expect_err("flush error must propagate");
        assert!(err_b.to_string().contains("ENOSPC"));
    }

    #[tokio::test]
    async fn ref_counting_standalone_preservation_and_ghost_pruning() {
        let dir = temp_test_dir("refcount");
        let audio_bytes = vec![0xAAu8; 4096];
        let cover_bytes = vec![0xFFu8, 0xD8, 0xFF, 0xD9];

        let mut routes = HashMap::new();
        for id in ["t1", "t2", "t3"] {
            routes.insert(format!("/audio/{id}"), (200, audio_bytes.clone()));
            routes.insert(format!("/cover/{id}.jpg"), (200, cover_bytes.clone()));
        }
        let (base_url, server_handle) = spawn_mock_http_server(routes).await;

        let resolve_count = Arc::new(AtomicUsize::new(0));
        let resolve_count_clone = Arc::clone(&resolve_count);
        let base_clone = base_url.clone();
        let resolver: ResolveStreamFn = Arc::new(move |vid, _q| {
            resolve_count_clone.fetch_add(1, Ordering::SeqCst);
            let url = format!("{base_clone}/audio/{vid}");
            Box::pin(async move {
                Ok(ResolvedStream {
                    audio_url: url,
                    video_sizes: Vec::new(),
                    mime_type: "audio/mp4".to_string(),
                    codec: "aac".to_string(),
                    ext: "m4a".to_string(),
                    bitrate_kbps: Some(256),
                    content_length: Some(4096),
                    headers: vec![],
                    is_local: false,
                    is_live: false,
                })
            })
        });

        let store = Arc::new(MemoryPersistence::default());
        let manager = DownloadManager::new(
            dir.clone(),
            DownloadQuality::Best,
            resolver,
            Some(store.clone()),
        );

        // 1. Download t1 standalone.
        manager
            .enqueue_track(sample_track_req(
                "t1",
                "Track One",
                Some(format!("{base_url}/cover/t1.jpg")),
            ))
            .unwrap();

        let snap = wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.tracks.contains_key("t1") && s.jobs.is_empty()
        })
        .await;
        assert_eq!(snap.total_bytes, 4096);
        assert!(manager.resolve_local_file("t1").is_some());
        assert!(manager.resolve_local_cover("t1").is_some());
        assert_eq!(resolve_count.load(Ordering::SeqCst), 1);

        // 2. Enqueue collection C1 containing [t1, t2]. t1 is already downloaded -> NOT re-resolved!
        manager
            .enqueue_collection(DownloadCollectionRequest {
                id: "col1".to_string(),
                playlist_id: Some("PL1".to_string()),
                kind: ItemKind::Album,
                title: "Album One".to_string(),
                subtitle: "Artist".to_string(),
                thumb_url: None,
                tracks: vec![
                    sample_track_req("t1", "Track One", Some(format!("{base_url}/cover/t1.jpg"))),
                    sample_track_req("t2", "Track Two", Some(format!("{base_url}/cover/t2.jpg"))),
                ],
            })
            .unwrap();

        // Batch persistence check: 1 collection upsert + 1 batch track upsert for t1.
        assert_eq!(store.upsert_collection_calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.upsert_tracks_batch_calls.load(Ordering::SeqCst), 1);

        wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.tracks.contains_key("t2") && s.jobs.is_empty()
        })
        .await;
        assert_eq!(resolve_count.load(Ordering::SeqCst), 2);

        // 3. Enqueue collection C2 containing [t2, t3].
        manager
            .enqueue_collection(DownloadCollectionRequest {
                id: "col2".to_string(),
                playlist_id: Some("PL2".to_string()),
                kind: ItemKind::Playlist,
                title: "Playlist Two".to_string(),
                subtitle: "User".to_string(),
                thumb_url: None,
                tracks: vec![
                    sample_track_req("t2", "Track Two", Some(format!("{base_url}/cover/t2.jpg"))),
                    sample_track_req(
                        "t3",
                        "Track Three",
                        Some(format!("{base_url}/cover/t3.jpg")),
                    ),
                ],
            })
            .unwrap();

        wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.tracks.contains_key("t3") && s.jobs.is_empty()
        })
        .await;
        assert_eq!(resolve_count.load(Ordering::SeqCst), 3);

        // Verify no leftover `.part` files exist.
        for entry in std::fs::read_dir(&dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".part."), "leftover part file found: {name}");
        }

        // 4. Remove C1: t1 MUST survive (standalone), t2 MUST survive (referenced by C2).
        manager.remove_collection("col1").await.unwrap();
        let snap_after_c1 = manager.snapshot();
        assert!(!snap_after_c1.collections.contains_key("col1"));
        assert!(snap_after_c1.tracks.contains_key("t1"));
        assert!(snap_after_c1.tracks.contains_key("t2"));
        assert!(manager.resolve_local_file("t1").is_some());
        assert!(manager.resolve_local_file("t2").is_some());

        // 5. Remove t3 individually: C2 still has t2 so C2 survives.
        let t3_file = manager.resolve_local_file("t3").unwrap();
        let t3_cover = manager.resolve_local_cover("t3").unwrap();
        manager.remove_track("t3").await.unwrap();
        assert!(!t3_file.exists());
        assert!(!t3_cover.exists());
        assert!(manager.snapshot().collections.contains_key("col2"));
        assert_eq!(
            manager.snapshot().collections["col2"].track_ids,
            vec!["t2".to_string()]
        );

        // 6. Remove t2 individually: C2 now has 0 downloaded tracks and 0 active jobs -> pruned!
        let t2_file = manager.resolve_local_file("t2").unwrap();
        manager.remove_track("t2").await.unwrap();
        assert!(!t2_file.exists());
        let final_snap = manager.snapshot();
        assert!(
            !final_snap.collections.contains_key("col2"),
            "ghost collection col2 should have been pruned"
        );
        assert!(final_snap.tracks.contains_key("t1"));
        assert!(manager.resolve_local_file("t1").is_some());

        server_handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_collection_removes_queued_before_aborting_active() {
        let dir = temp_test_dir("cancel_order");
        let resolved_ids = Arc::new(Mutex::new(Vec::<String>::new()));
        let active_started = Arc::new(Notify::new());
        let release_gate = Arc::new(Notify::new());

        let resolved_clone = Arc::clone(&resolved_ids);
        let started_clone = Arc::clone(&active_started);
        let gate_clone = Arc::clone(&release_gate);

        let resolver: ResolveStreamFn = Arc::new(move |vid, _q| {
            let resolved_clone = Arc::clone(&resolved_clone);
            let started_clone = Arc::clone(&started_clone);
            let gate_clone = Arc::clone(&gate_clone);
            Box::pin(async move {
                {
                    let mut guard = resolved_clone.lock().unwrap();
                    guard.push(vid);
                    if guard.len() >= MAX_CONCURRENT_DOWNLOADS {
                        started_clone.notify_one();
                    }
                }
                // Park inside resolver until cancelled or released.
                gate_clone.notified().await;
                Err(CoreError::Stream("gate released".into()))
            })
        });

        let manager = DownloadManager::new(dir.clone(), DownloadQuality::Best, resolver, None);

        manager
            .enqueue_collection(DownloadCollectionRequest {
                id: "col_cancel".to_string(),
                playlist_id: None,
                kind: ItemKind::Album,
                title: "Cancel Album".to_string(),
                subtitle: "Artist".to_string(),
                thumb_url: None,
                tracks: vec![
                    sample_track_req("c1", "Track 1", None),
                    sample_track_req("c2", "Track 2", None),
                    sample_track_req("c3", "Track 3", None),
                    sample_track_req("c4", "Track 4", None),
                ],
            })
            .unwrap();

        // Wait until both concurrency slots are actively in-flight (c1, c2) while c3, c4 are queued.
        tokio::time::timeout(Duration::from_secs(5), active_started.notified())
            .await
            .expect("active workers should start");

        // Verify collection is marked active and remove_collection_if_idle refuses.
        assert!(manager.active_collections().contains("col_cancel"));
        assert!(
            !manager
                .remove_collection_if_idle("col_cancel")
                .await
                .unwrap()
        );

        // Cancel collection: MUST remove queued c3 & c4 BEFORE aborting c1 & c2.
        manager.cancel_collection("col_cancel");
        release_gate.notify_waiters();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let started = resolved_ids.lock().unwrap().clone();
        assert_eq!(
            started.len(),
            MAX_CONCURRENT_DOWNLOADS,
            "queued jobs must NEVER be pumped after cancel_collection; resolved={started:?}"
        );
        assert!(!started.contains(&"c3".to_string()));
        assert!(!started.contains(&"c4".to_string()));

        let snap = manager.snapshot();
        assert!(snap.jobs.is_empty());
        assert!(!snap.collections.contains_key("col_cancel"));
        assert!(manager.active_collections().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pause_resume_retry_failed_clear_failed_and_set_directory() {
        let dir1 = temp_test_dir("dir1");
        let dir2 = temp_test_dir("dir2");

        let mut routes = HashMap::new();
        routes.insert("/audio/p1".to_string(), (200, vec![0x55u8; 2048]));
        routes.insert("/audio/p2".to_string(), (200, vec![0x66u8; 2048]));
        let (base_url, server_handle) = spawn_mock_http_server(routes).await;

        let fail_p1_once = Arc::new(AtomicUsize::new(0));
        let fail_flag = Arc::clone(&fail_p1_once);
        let base_clone = base_url.clone();

        let resolver: ResolveStreamFn = Arc::new(move |vid, _q| {
            let fail_flag = Arc::clone(&fail_flag);
            let base_clone = base_clone.clone();
            Box::pin(async move {
                if vid == "p1" && fail_flag.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(CoreError::Stream(
                        "Requested format is not available. Use --list-formats".into(),
                    ));
                }
                Ok(ResolvedStream {
                    audio_url: format!("{base_clone}/audio/{vid}"),
                    video_sizes: Vec::new(),
                    mime_type: "audio/mp4".to_string(),
                    codec: "aac".to_string(),
                    ext: "m4a".to_string(),
                    bitrate_kbps: Some(128),
                    content_length: Some(2048),
                    headers: vec![],
                    is_local: false,
                    is_live: false,
                })
            })
        });

        let manager = DownloadManager::new(dir1.clone(), DownloadQuality::High, resolver, None);

        // Pause prevents enqueued tracks from starting.
        manager.pause();
        assert!(manager.is_paused());
        manager
            .enqueue_track(sample_track_req("p1", "Paused Track", None))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(manager.snapshot().jobs.len(), 1);
        assert_eq!(manager.snapshot().jobs[0].status, DownloadJobStatus::Queued);

        // Resume triggers first attempt, which fails with a humanized error (no --list-formats).
        manager.resume();
        let failed_snap = wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.jobs.iter().any(|j| j.status == DownloadJobStatus::Failed)
        })
        .await;
        let err_msg = failed_snap.jobs[0].error.as_deref().unwrap_or("");
        assert!(!err_msg.contains("--list-formats"));
        assert!(err_msg.to_ascii_lowercase().contains("format"));

        // Retry succeeds!
        manager.retry_failed();
        wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.tracks.contains_key("p1") && s.jobs.is_empty()
        })
        .await;

        let p1_path_before = manager.resolve_local_file("p1").unwrap();
        assert!(p1_path_before.starts_with(&dir1));

        // Switching directory preserves p1 resolution while new track p2 downloads into dir2.
        manager.set_directory(&dir2).await.unwrap();
        assert_eq!(manager.directory(), dir2);
        assert_eq!(manager.resolve_local_file("p1"), Some(p1_path_before));

        manager
            .enqueue_track(sample_track_req("p2", "New Dir Track", None))
            .unwrap();
        wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.tracks.contains_key("p2") && s.jobs.is_empty()
        })
        .await;
        let p2_path = manager.resolve_local_file("p2").unwrap();
        assert!(p2_path.starts_with(&dir2));

        server_handle.abort();
        let _ = std::fs::remove_dir_all(&dir1);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[tokio::test]
    async fn clear_failed_cancel_all_and_remove_active_collection_with_trait_resolver() {
        let dir = temp_test_dir("clear_and_active_remove");
        let started_count = Arc::new(AtomicUsize::new(0));
        let active_notify = Arc::new(Notify::new());
        let gate = Arc::new(Notify::new());

        struct TraitResolver {
            started_count: Arc<AtomicUsize>,
            active_notify: Arc<Notify>,
            gate: Arc<Notify>,
        }

        impl DownloadResolver for TraitResolver {
            fn resolve_stream(
                &self,
                video_id: String,
                _quality: DownloadQuality,
            ) -> ResolveStreamFuture {
                let started_count = Arc::clone(&self.started_count);
                let active_notify = Arc::clone(&self.active_notify);
                let gate = Arc::clone(&self.gate);
                Box::pin(async move {
                    if video_id == "fail_id" {
                        return Err(CoreError::Stream("HTTP 403 Forbidden".into()));
                    }
                    if started_count.fetch_add(1, Ordering::SeqCst) + 1 >= MAX_CONCURRENT_DOWNLOADS
                    {
                        active_notify.notify_one();
                    }
                    gate.notified().await;
                    Err(CoreError::Stream("cancelled".into()))
                })
            }
        }

        let manager = DownloadManager::with_resolver(
            dir.clone(),
            DownloadQuality::Normal,
            Arc::new(TraitResolver {
                started_count: Arc::clone(&started_count),
                active_notify: Arc::clone(&active_notify),
                gate: Arc::clone(&gate),
            }),
            None,
        );

        assert_eq!(
            format_speed(2.4 * 1024.0 * 1024.0).as_deref(),
            Some("2.4 MB/s")
        );
        assert_eq!(format_speed(0.0), None);

        // Failed job inside a collection is cleared & ghost collection pruned on clear_failed().
        manager
            .enqueue_collection(DownloadCollectionRequest {
                id: "col_fail".to_string(),
                playlist_id: None,
                kind: ItemKind::Playlist,
                title: "Failing List".to_string(),
                subtitle: String::new(),
                thumb_url: None,
                tracks: vec![sample_track_req("fail_id", "Broken", None)],
            })
            .unwrap();

        wait_for_snapshot(&manager, Duration::from_secs(5), |s| {
            s.jobs.iter().any(|j| j.status == DownloadJobStatus::Failed)
        })
        .await;

        manager.clear_failed();
        let after_clear = manager.snapshot();
        assert!(after_clear.jobs.is_empty());
        assert!(!after_clear.collections.contains_key("col_fail"));

        // remove_collection while active cancels its jobs cleanly before removing.
        manager
            .enqueue_collection(DownloadCollectionRequest {
                id: "col_active".to_string(),
                playlist_id: None,
                kind: ItemKind::Album,
                title: "Active Album".to_string(),
                subtitle: String::new(),
                thumb_url: None,
                tracks: vec![
                    sample_track_req("a1", "A1", None),
                    sample_track_req("a2", "A2", None),
                    sample_track_req("a3", "A3", None),
                ],
            })
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), active_notify.notified())
            .await
            .expect("active downloads should start");

        manager.remove_collection("col_active").await.unwrap();
        gate.notify_waiters();
        tokio::time::sleep(Duration::from_millis(30)).await;

        assert_eq!(
            started_count.load(Ordering::SeqCst),
            MAX_CONCURRENT_DOWNLOADS
        );
        assert!(manager.snapshot().jobs.is_empty());
        assert!(!manager.snapshot().collections.contains_key("col_active"));

        // cancel_all clears queued tracks before aborting active ones.
        manager.pause();
        manager
            .enqueue_track(sample_track_req("q1", "Q1", None))
            .unwrap();
        manager
            .enqueue_track(sample_track_req("q2", "Q2", None))
            .unwrap();
        assert_eq!(manager.snapshot().jobs.len(), 2);
        manager.cancel_track("q1");
        assert_eq!(manager.snapshot().jobs.len(), 1);
        manager.cancel_all();
        assert!(manager.snapshot().jobs.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

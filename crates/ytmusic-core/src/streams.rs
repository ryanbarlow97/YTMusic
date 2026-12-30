use crate::error::{CoreError, CoreResult};
use crate::types::{AudioQuality, DownloadQuality, ResolvedStream, VideoQuality};
use serde_json::Value;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, RwLock};
use tokio::time::timeout;

/// Fallback `yt-dlp` format selector when audio-only adaptive streams are unavailable.
pub const MUXED_FALLBACK_SELECTOR: &str = "best[acodec!=none]/best";

/// Default lifetime of resolved stream URLs in [`StreamCache`] (20 minutes).
pub const DEFAULT_STREAM_CACHE_TTL: Duration = Duration::from_secs(20 * 60);

const NORMAL_AUDIO_TARGET_KBPS: u32 = 128;
const MIN_USABLE_AUDIO_KBPS: u32 = 32;
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const YTDLP_RESOLVE_TIMEOUT: Duration = Duration::from_secs(30);
const YTDLP_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const STREAM_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_AVAILABLE_AT_WAIT_SECS: f64 = 15.0;
const AVAILABLE_AT_SAFETY_MARGIN_SECS: f64 = 0.45;
const CACHE_PRUNE_THRESHOLD: usize = 64;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// Internal Normalized Format Candidate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FormatCandidate {
    url: String,
    itag: Option<u32>,
    mime_type: String,
    ext: String,
    audio_codec: Option<String>,
    video_codec: Option<String>,
    has_audio: bool,
    has_video: bool,
    bitrate_kbps: Option<u32>,
    content_length: Option<u64>,
    height: Option<u32>,
    fps: Option<u32>,
    quality_label: Option<String>,
    headers: Vec<(String, String)>,
    is_direct_http: bool,
    is_default_audio_track: bool,
    is_drc: bool,
    available_at: Option<f64>,
}

impl FormatCandidate {
    fn is_audio_only(&self) -> bool {
        self.has_audio && !self.has_video
    }

    fn is_video_only(&self) -> bool {
        self.has_video && !self.has_audio
    }

    fn resolved_audio_codec(&self) -> String {
        if let Some(codec) = &self.audio_codec {
            return codec.clone();
        }
        infer_audio_codec(&self.mime_type, &self.ext).to_string()
    }

    fn resolved_video_label(&self) -> Option<String> {
        if let Some(label) = &self.quality_label {
            let trimmed = label.trim();
            if !trimmed.is_empty() && trimmed.as_bytes()[0].is_ascii_digit() {
                return Some(trimmed.to_string());
            }
        }
        self.height.map(|h| format!("{h}p"))
    }
}

// ---------------------------------------------------------------------------
// Tier 1: Direct Innertube `/player` Adaptive Format Selection
// ---------------------------------------------------------------------------

/// Extracts a playable [`ResolvedStream`] directly from an Innertube `/player` JSON payload.
///
/// Returns `None` when:
/// - `playabilityStatus.status` is not `"OK"`,
/// - `streamingData` is missing, or
/// - no direct-URL audio format exists (ciphered `signatureCipher`/`cipher` formats are skipped so
///   the Tier 2 `yt-dlp` resolver can handle them).
pub fn extract_from_player_json(
    player_json: &Value,
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
) -> Option<ResolvedStream> {
    let status = player_json
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)?;
    if status != "OK" {
        return None;
    }

    let streaming_data = player_json.get("streamingData")?;
    let mut candidates = Vec::new();

    if let Some(adaptive) = streaming_data
        .get("adaptiveFormats")
        .and_then(Value::as_array)
    {
        for fmt in adaptive {
            if let Some(candidate) = parse_innertube_format(fmt, false) {
                candidates.push(candidate);
            }
        }
    }

    if let Some(muxed) = streaming_data.get("formats").and_then(Value::as_array) {
        for fmt in muxed {
            if let Some(candidate) = parse_innertube_format(fmt, true) {
                candidates.push(candidate);
            }
        }
    }

    // For live broadcasts (where adaptiveFormats only contain yt_live_broadcast DASH stubs),
    // include `streamingData.hlsManifestUrl` so Tier 1 (`VISIONOS`) resolves live radio stations
    // in ~0.3s; `probe_stream_url` strictly verifies an actual audio segment returns 2xx.
    if let Some(hls_url) = streaming_data
        .get("hlsManifestUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        candidates.push(FormatCandidate {
            url: hls_url.to_string(),
            itag: None,
            mime_type: "application/vnd.apple.mpegurl".to_string(),
            ext: "m3u8".to_string(),
            audio_codec: Some("aac".to_string()),
            video_codec: None,
            has_audio: true,
            has_video: false,
            bitrate_kbps: Some(128),
            content_length: None,
            height: None,
            fps: None,
            quality_label: None,
            headers: Vec::new(),
            is_direct_http: false,
            is_default_audio_track: true,
            is_drc: false,
            available_at: None,
        });
    }

    let is_live = player_json
        .pointer("/videoDetails/isLive")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || (player_json
            .pointer("/videoDetails/isLiveContent")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && player_json
                .pointer("/videoDetails/lengthSeconds")
                .and_then(Value::as_str)
                .is_some_and(|s| s == "0"));

    select_best_stream(
        &candidates,
        audio_quality,
        video_quality,
        want_video,
        is_live,
    )
}

fn parse_innertube_format(fmt: &Value, is_muxed_list: bool) -> Option<FormatCandidate> {
    // Skip signature-ciphered formats cleanly so Tier 2 handles signature deciphering.
    let has_cipher = fmt
        .get("signatureCipher")
        .or_else(|| fmt.get("cipher"))
        .is_some_and(|v| !v.is_null());
    if has_cipher {
        return None;
    }

    let url = fmt.get("url").and_then(Value::as_str)?.trim();
    if url.is_empty() || is_live_dash_stub_url(url) {
        return None;
    }

    let raw_mime = fmt.get("mimeType").and_then(Value::as_str).unwrap_or("");
    let mime_base = parse_base_mime(raw_mime);
    let raw_codecs = extract_codecs_param(raw_mime);

    let mut audio_codec = None;
    let mut video_codec = None;
    for raw in &raw_codecs {
        if is_video_codec_token(raw) {
            if video_codec.is_none() {
                video_codec = Some(normalize_video_codec(raw));
            }
        } else if is_audio_codec_token(raw) && audio_codec.is_none() {
            audio_codec = Some(normalize_audio_codec(raw));
        }
    }

    let is_audio_mime = mime_base.starts_with("audio/");
    let is_video_mime = mime_base.starts_with("video/");

    let has_audio = is_audio_mime
        || is_muxed_list
        || audio_codec.is_some()
        || fmt.get("audioChannels").is_some_and(|v| !v.is_null())
        || fmt.get("audioQuality").is_some_and(|v| !v.is_null());
    let has_video = is_video_mime || video_codec.is_some() || json_u32(fmt.get("height")).is_some();

    if !has_audio && !has_video {
        return None;
    }

    if audio_codec.is_none()
        && is_audio_mime
        && let Some(first) = raw_codecs.first()
    {
        audio_codec = Some(normalize_audio_codec(first));
    }
    if video_codec.is_none()
        && is_video_mime
        && !has_audio
        && let Some(first) = raw_codecs.first()
    {
        video_codec = Some(normalize_video_codec(first));
    }

    let ext = ext_from_mime(&mime_base, has_audio && !has_video).to_string();
    let mime_type = if mime_base.is_empty() {
        mime_from_ext(&ext, has_audio && !has_video).to_string()
    } else {
        mime_base
    };

    let bps = json_u64(fmt.get("averageBitrate"))
        .filter(|&v| v > 0)
        .or_else(|| json_u64(fmt.get("bitrate")).filter(|&v| v > 0));
    let bitrate_kbps = bps.map(bps_to_kbps);

    let content_length = json_u64(fmt.get("contentLength")).filter(|&v| v > 0);
    let height = json_u32(fmt.get("height")).filter(|&v| v > 0);
    let fps = json_u32(fmt.get("fps")).filter(|&v| v > 0);
    let itag = json_u32(fmt.get("itag"));
    let quality_label = fmt
        .get("qualityLabel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let is_default_audio_track = fmt
        .pointer("/audioTrack/audioIsDefault")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let is_drc = fmt.get("isDrc").and_then(Value::as_bool).unwrap_or(false);

    Some(FormatCandidate {
        url: url.to_string(),
        itag,
        mime_type,
        ext,
        audio_codec,
        video_codec,
        has_audio,
        has_video,
        bitrate_kbps,
        content_length,
        height,
        fps,
        quality_label,
        headers: Vec::new(),
        is_direct_http: true,
        is_default_audio_track,
        is_drc,
        available_at: None,
    })
}

// ---------------------------------------------------------------------------
// Shared Audio / Video Format Selection Engine (Tier 1 & Tier 2)
// ---------------------------------------------------------------------------

fn select_best_stream(
    candidates: &[FormatCandidate],
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
    is_live: bool,
) -> Option<ResolvedStream> {
    select_best_stream_with_availability(
        candidates,
        audio_quality,
        video_quality,
        want_video,
        is_live,
    )
    .map(|(stream, _)| stream)
}

fn is_manifest_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains(".m3u8")
        || lower.contains(".mpd")
        || lower.contains("/api/manifest/")
        || lower.contains("manifest.googlevideo.com")
}

/// YouTube live broadcast DASH template URLs (`source=yt_live_broadcast` / `live=1` without
/// an HLS manifest path) return an ~8 KB non-playable stub when fetched as a single file;
/// live streams must be consumed via HLS (`m3u8`).
fn is_live_dash_stub_url(url: &str) -> bool {
    if is_manifest_url(url) {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    lower.contains("source=yt_live_broadcast")
        || lower.contains("/source/yt_live_broadcast/")
        || lower.contains("&live=1")
}

fn select_best_stream_with_availability(
    candidates: &[FormatCandidate],
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
    is_live: bool,
) -> Option<(ResolvedStream, Option<f64>)> {
    // 1. Prefer direct HTTP(S) progressive audio-only streams, then direct muxed streams.
    let direct_audio_only: Vec<&FormatCandidate> = candidates
        .iter()
        .filter(|c| {
            c.is_audio_only()
                && c.is_direct_http
                && !is_manifest_url(&c.url)
                && !is_live_dash_stub_url(&c.url)
        })
        .collect();
    let direct_muxed: Vec<&FormatCandidate> = candidates
        .iter()
        .filter(|c| {
            c.has_audio
                && c.has_video
                && c.is_direct_http
                && !is_manifest_url(&c.url)
                && !is_live_dash_stub_url(&c.url)
        })
        .collect();

    // 2. Fall back to HLS audio-only manifests (e.g. itag 234 / 233 on 24/7 live stations)
    //    which `ytmusic-audio`'s pure-Rust `HlsAudioStream` decodes directly.
    let hls_audio_only: Vec<&FormatCandidate> = candidates
        .iter()
        .filter(|c| c.is_audio_only() && is_manifest_url(&c.url))
        .collect();

    let (audio_pool, using_hls) = if !direct_audio_only.is_empty() {
        (direct_audio_only, false)
    } else if !direct_muxed.is_empty() {
        (direct_muxed, false)
    } else if !hls_audio_only.is_empty() {
        (hls_audio_only, true)
    } else {
        return None;
    };

    let chosen_audio = if using_hls {
        audio_pool.iter().copied().max_by_key(|c| {
            (
                c.bitrate_kbps.unwrap_or(0),
                u8::from(c.itag == Some(234)),
                c.itag.unwrap_or(0),
            )
        })?
    } else {
        select_best_audio(&audio_pool, audio_quality)?
    };

    let mut available_at = chosen_audio.available_at;

    let (video_url, video_quality_label) = if want_video {
        let video_only: Vec<&FormatCandidate> =
            candidates.iter().filter(|c| c.is_video_only()).collect();
        let chosen_video = if !video_only.is_empty() {
            select_best_video(&video_only, video_quality)
        } else if chosen_audio.has_video {
            Some(chosen_audio)
        } else {
            let any_video: Vec<&FormatCandidate> =
                candidates.iter().filter(|c| c.has_video).collect();
            select_best_video(&any_video, video_quality)
        };

        match chosen_video {
            Some(v) => {
                if let Some(v_at) = v.available_at {
                    available_at = Some(available_at.map_or(v_at, |a| a.max(v_at)));
                }
                (Some(v.url.clone()), v.resolved_video_label())
            }
            None => (None, None),
        }
    } else {
        (None, None)
    };

    let (final_mime, final_ext, final_codec) = if using_hls {
        (
            "application/vnd.apple.mpegurl".to_string(),
            "m3u8".to_string(),
            "aac".to_string(),
        )
    } else {
        (
            chosen_audio.mime_type.clone(),
            chosen_audio.ext.clone(),
            chosen_audio.resolved_audio_codec(),
        )
    };

    let stream_is_live = is_live
        || (using_hls && {
            let lower = chosen_audio.url.to_ascii_lowercase();
            lower.contains("source/yt_live_broadcast") || lower.contains("source=yt_live_broadcast")
        });

    Some((
        ResolvedStream {
            audio_url: chosen_audio.url.clone(),
            video_url,
            mime_type: final_mime,
            codec: final_codec,
            ext: final_ext,
            bitrate_kbps: chosen_audio.bitrate_kbps,
            content_length: if using_hls {
                None
            } else {
                chosen_audio.content_length
            },
            video_quality_label,
            headers: chosen_audio.headers.clone(),
            is_local: false,
            is_live: stream_is_live,
        },
        available_at,
    ))
}

fn select_best_audio<'a>(
    pool: &[&'a FormatCandidate],
    quality: AudioQuality,
) -> Option<&'a FormatCandidate> {
    if pool.is_empty() {
        return None;
    }

    // Prefer direct HTTP(S) streams over segmented manifests when available.
    let direct: Vec<&FormatCandidate> = pool.iter().copied().filter(|c| c.is_direct_http).collect();
    let pool = if direct.is_empty() {
        pool
    } else {
        direct.as_slice()
    };

    // Prefer default/original audio tracks over non-default dubbed tracks when available.
    let defaults: Vec<&FormatCandidate> = pool
        .iter()
        .copied()
        .filter(|c| c.is_default_audio_track)
        .collect();
    let pool = if defaults.is_empty() {
        pool
    } else {
        defaults.as_slice()
    };

    match quality {
        AudioQuality::High => pool.iter().copied().max_by_key(|c| {
            (
                c.bitrate_kbps.unwrap_or(0),
                audio_codec_rank(&c.resolved_audio_codec()),
                !c.is_drc,
                high_audio_itag_bonus(c.itag),
            )
        }),
        AudioQuality::Normal => pool.iter().copied().min_by_key(|c| {
            let (has_known_bitrate, distance, prefer_at_or_above) = match c.bitrate_kbps {
                Some(kbps) => (
                    0u8,
                    kbps.abs_diff(NORMAL_AUDIO_TARGET_KBPS),
                    u8::from(kbps < NORMAL_AUDIO_TARGET_KBPS),
                ),
                None => (1u8, u32::MAX, 1u8),
            };
            (
                has_known_bitrate,
                distance,
                u8::MAX - audio_codec_rank(&c.resolved_audio_codec()),
                u8::from(c.is_drc),
                prefer_at_or_above,
            )
        }),
        AudioQuality::Low => {
            let usable: Vec<&FormatCandidate> = pool
                .iter()
                .copied()
                .filter(|c| c.bitrate_kbps.is_some_and(|b| b >= MIN_USABLE_AUDIO_KBPS))
                .collect();
            if !usable.is_empty() {
                usable.into_iter().min_by_key(|c| {
                    (
                        c.bitrate_kbps.unwrap_or(u32::MAX),
                        u8::MAX - audio_codec_rank(&c.resolved_audio_codec()),
                        u8::from(c.is_drc),
                    )
                })
            } else {
                pool.iter().copied().max_by_key(|c| {
                    (
                        c.bitrate_kbps.unwrap_or(0),
                        audio_codec_rank(&c.resolved_audio_codec()),
                        !c.is_drc,
                    )
                })
            }
        }
    }
}

fn select_best_video<'a>(
    pool: &[&'a FormatCandidate],
    quality: VideoQuality,
) -> Option<&'a FormatCandidate> {
    if pool.is_empty() {
        return None;
    }

    let direct: Vec<&FormatCandidate> = pool.iter().copied().filter(|c| c.is_direct_http).collect();
    let pool = if direct.is_empty() {
        pool
    } else {
        direct.as_slice()
    };

    if let Some(max_height) = quality.max_height() {
        let within_cap: Vec<&FormatCandidate> = pool
            .iter()
            .copied()
            .filter(|c| c.height.is_some_and(|h| h <= max_height))
            .collect();

        if !within_cap.is_empty() {
            return within_cap.into_iter().max_by_key(|c| {
                (
                    c.height.unwrap_or(0),
                    video_codec_rank(c),
                    c.fps.unwrap_or(0),
                    c.bitrate_kbps.unwrap_or(0),
                )
            });
        }

        // All available formats exceed the requested cap: choose the lowest resolution available.
        return pool.iter().copied().min_by_key(|c| {
            (
                c.height.unwrap_or(u32::MAX),
                u8::MAX - video_codec_rank(c),
                c.bitrate_kbps.unwrap_or(u32::MAX),
            )
        });
    }

    pool.iter().copied().max_by_key(|c| {
        (
            c.height.unwrap_or(0),
            video_codec_rank(c),
            c.fps.unwrap_or(0),
            c.bitrate_kbps.unwrap_or(0),
        )
    })
}

fn audio_codec_rank(codec: &str) -> u8 {
    match codec {
        "flac" => 4,
        "opus" => 3,
        "aac" | "mp4a" => 2,
        "vorbis" => 1,
        _ => 0,
    }
}

fn high_audio_itag_bonus(itag: Option<u32>) -> u8 {
    match itag {
        Some(774 | 251) => 3,
        Some(141) => 2,
        Some(140) => 1,
        _ => 0,
    }
}

fn video_codec_rank(candidate: &FormatCandidate) -> u8 {
    let codec = candidate.video_codec.as_deref().unwrap_or("");
    let is_mp4 = candidate.ext == "mp4" || candidate.mime_type == "video/mp4";
    match codec {
        "h264" | "avc1" if is_mp4 => 4,
        "h264" | "avc1" => 3,
        "vp9" => 2,
        "av1" => 1,
        _ if is_mp4 => 2,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Download Format Selectors
// ---------------------------------------------------------------------------

/// Returns the `yt-dlp` `-f` format selector string for the requested [`DownloadQuality`].
pub fn format_selector_for(quality: DownloadQuality) -> &'static str {
    match quality {
        DownloadQuality::Best => "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio",
        DownloadQuality::High => "bestaudio[abr<=160]/bestaudio",
        DownloadQuality::Normal => "bestaudio[abr<=96]/bestaudio",
    }
}

// ---------------------------------------------------------------------------
// Cross-Platform `yt-dlp` Discovery & Version Probing
// ---------------------------------------------------------------------------

/// Returns the platform-appropriate `yt-dlp` executable filename.
pub fn ytdlp_binary_name() -> &'static str {
    #[cfg(windows)]
    {
        "yt-dlp.exe"
    }
    #[cfg(not(windows))]
    {
        "yt-dlp"
    }
}

/// Locates `yt-dlp` by checking `bin_dir`, `PATH`, and common platform install directories.
pub fn find_ytdlp(bin_dir: &Path) -> Option<PathBuf> {
    let name = ytdlp_binary_name();

    let managed = bin_dir.join(name);
    if is_executable_file(&managed) {
        return Some(managed);
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    for dir in common_ytdlp_dirs() {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }

    None
}

fn common_ytdlp_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    #[cfg(not(windows))]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/usr/bin"));
        dirs.push(PathBuf::from("/snap/bin"));

        if let Some(base) = directories::BaseDirs::new() {
            let home = base.home_dir();
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".nix-profile").join("bin"));
        } else if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".nix-profile").join("bin"));
        }
    }

    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local_app_data);
            dirs.push(base.join("Programs").join("yt-dlp"));
            dirs.push(base.join("Microsoft").join("WinGet").join("Links"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            dirs.push(home.join("scoop").join("shims"));
            dirs.push(home.join(".local").join("bin"));
        }
        if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
            dirs.push(PathBuf::from(program_data).join("chocolatey").join("bin"));
        }
    }

    dirs
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Probes the installed `yt-dlp` binary version with a 5-second timeout.
pub async fn probe_ytdlp_version(ytdlp: &Path) -> Option<String> {
    let mut cmd = build_ytdlp_command(ytdlp);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let output = timeout(VERSION_PROBE_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

// ---------------------------------------------------------------------------
// Secure Netscape Cookie File & RAII Cleanup Guard
// ---------------------------------------------------------------------------

/// RAII guard for a temporary Netscape-format cookie file that deletes itself on drop.
#[derive(Debug)]
pub struct TempCookieFile {
    path: PathBuf,
}

impl TempCookieFile {
    /// Writes a unique temporary Netscape cookie file in `dir` with restricted permissions.
    pub fn create(cookie_header: &str, dir: &Path) -> CoreResult<Self> {
        write_netscape_cookies_file(cookie_header, dir)
    }

    /// Returns the filesystem path to the temporary cookie file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TempCookieFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCookieFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Formats an HTTP `Cookie` header into Netscape cookie file lines covering both
/// `.youtube.com` and `.music.youtube.com`.
pub fn format_netscape_cookies(cookie_header: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for segment in cookie_header.split(';') {
        let trimmed = segment.trim();
        let Some((raw_name, raw_value)) = trimmed.split_once('=') else {
            continue;
        };
        let name = raw_name.trim();
        let value = raw_value.trim();
        if name.is_empty()
            || name.contains(['\r', '\n', '\t'])
            || value.contains(['\r', '\n', '\t'])
        {
            continue;
        }
        out.push_str(&format!(
            ".youtube.com\tTRUE\t/\tTRUE\t0\t{name}\t{value}\n"
        ));
        out.push_str(&format!(
            ".music.youtube.com\tTRUE\t/\tTRUE\t0\t{name}\t{value}\n"
        ));
    }
    out
}

/// Writes an HTTP `Cookie` header into a unique temporary Netscape cookie file inside `dir`.
///
/// On Unix platforms the file is atomically created with `0o600` permissions. The returned
/// [`TempCookieFile`] guard removes the file automatically when dropped.
pub fn write_netscape_cookies_file(cookie_header: &str, dir: &Path) -> CoreResult<TempCookieFile> {
    let content = format_netscape_cookies(cookie_header);
    if content.lines().count() <= 1 {
        return Err(CoreError::Config(
            "cookie header contains no valid name=value pairs".into(),
        ));
    }

    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("ytmusic-cookies-{}.txt", uuid::Uuid::new_v4()));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(&path)?;
    // Wrap immediately so any write failure still deletes the partially created file.
    let guard = TempCookieFile { path };
    file.write_all(content.as_bytes())?;
    file.flush()?;
    Ok(guard)
}

// ---------------------------------------------------------------------------
// Tier 2: `yt-dlp` Stream Resolver
// ---------------------------------------------------------------------------

/// Parses a `yt-dlp -J` JSON payload into a [`ResolvedStream`] using the shared audio/video
/// quality selection rules and muxed fallback.
pub fn extract_from_ytdlp_json(
    info_json: &Value,
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
) -> Option<ResolvedStream> {
    extract_from_ytdlp_json_with_availability(info_json, audio_quality, video_quality, want_video)
        .map(|(stream, _)| stream)
}

fn extract_from_ytdlp_json_with_availability(
    info_json: &Value,
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
) -> Option<(ResolvedStream, Option<f64>)> {
    let root_headers = extract_http_headers(info_json.get("http_headers"));
    let raw_formats: Vec<&Value> = match info_json.get("formats").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() => arr.iter().collect(),
        _ => vec![info_json],
    };

    let has_preferred_language = raw_formats.iter().any(|fmt| {
        fmt.get("language_preference")
            .and_then(Value::as_i64)
            .is_some_and(|pref| pref > 0)
    });

    let is_live = info_json
        .get("is_live")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || info_json
            .get("live_status")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("is_live"));

    let candidates: Vec<FormatCandidate> = raw_formats
        .into_iter()
        .filter_map(|fmt| parse_ytdlp_format(fmt, &root_headers, has_preferred_language))
        .collect();

    select_best_stream_with_availability(
        &candidates,
        audio_quality,
        video_quality,
        want_video,
        is_live,
    )
}

fn parse_ytdlp_format(
    fmt: &Value,
    root_headers: &[(String, String)],
    has_preferred_language: bool,
) -> Option<FormatCandidate> {
    let url = fmt.get("url").and_then(Value::as_str)?.trim();
    if url.is_empty() {
        return None;
    }

    let protocol = fmt
        .get("protocol")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    let ext = fmt
        .get("ext")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let raw_vcodec = fmt
        .get("vcodec")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_acodec = fmt
        .get("acodec")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Skip storyboard / image-only / MHTML formats.
    if ext == "mhtml"
        || protocol.as_deref() == Some("mhtml")
        || raw_vcodec.is_some_and(|v| v.eq_ignore_ascii_case("images"))
    {
        return None;
    }

    let height = json_u32(fmt.get("height")).filter(|&v| v > 0);
    let width = json_u32(fmt.get("width")).filter(|&v| v > 0);
    let fps = json_f64(fmt.get("fps"))
        .filter(|&v| v > 0.0)
        .map(|v| v.round() as u32);

    let video_ext = fmt
        .get("video_ext")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));
    let audio_ext = fmt
        .get("audio_ext")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));

    let has_video = match raw_vcodec {
        Some(v) if v.eq_ignore_ascii_case("none") => false,
        Some(_) => true,
        None => height.is_some() || width.is_some() || video_ext.is_some(),
    };
    let has_audio = match raw_acodec {
        Some(a) if a.eq_ignore_ascii_case("none") => false,
        Some(_) => true,
        None => {
            audio_ext.is_some()
                || !has_video
                || matches!(
                    ext.as_str(),
                    "m4a" | "mp3" | "opus" | "ogg" | "flac" | "aac" | "wav" | "mp4" | "webm"
                )
        }
    };

    if !has_audio && !has_video {
        return None;
    }

    let audio_codec = raw_acodec
        .filter(|s| !s.eq_ignore_ascii_case("none"))
        .map(normalize_audio_codec);
    let video_codec = raw_vcodec
        .filter(|s| !s.eq_ignore_ascii_case("none"))
        .map(normalize_video_codec);

    let is_audio_only = has_audio && !has_video;
    let normalized_ext = if !ext.is_empty() {
        ext
    } else if is_audio_only {
        audio_ext.unwrap_or("webm").to_ascii_lowercase()
    } else {
        video_ext.unwrap_or("mp4").to_ascii_lowercase()
    };

    let mime_type = fmt
        .get("mime_type")
        .and_then(Value::as_str)
        .map(parse_base_mime)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| mime_from_ext(&normalized_ext, is_audio_only).to_string());

    let bitrate_kbps = if is_audio_only {
        json_f64(fmt.get("abr"))
            .filter(|&v| v > 0.0)
            .or_else(|| json_f64(fmt.get("tbr")).filter(|&v| v > 0.0))
    } else if has_video && !has_audio {
        json_f64(fmt.get("vbr"))
            .filter(|&v| v > 0.0)
            .or_else(|| json_f64(fmt.get("tbr")).filter(|&v| v > 0.0))
    } else {
        json_f64(fmt.get("abr"))
            .filter(|&v| v > 0.0)
            .or_else(|| json_f64(fmt.get("tbr")).filter(|&v| v > 0.0))
    }
    .map(|kbps| kbps.round().max(1.0) as u32);

    let content_length = json_u64(fmt.get("filesize"))
        .filter(|&v| v > 0)
        .or_else(|| json_u64(fmt.get("filesize_approx")).filter(|&v| v > 0));

    let format_id = fmt.get("format_id").and_then(Value::as_str).unwrap_or("");
    let itag = format_id
        .split('-')
        .next()
        .and_then(|prefix| prefix.parse::<u32>().ok());
    let format_note = fmt
        .get("format_note")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let is_drc = format_id.to_ascii_lowercase().contains("-drc")
        || format_note
            .as_deref()
            .is_some_and(|n| n.to_ascii_uppercase().contains("DRC"));

    let is_direct_http = matches!(
        protocol.as_deref(),
        None | Some("") | Some("https") | Some("http")
    ) && !is_manifest_url(url);

    let is_default_audio_track = if has_preferred_language {
        fmt.get("language_preference")
            .and_then(Value::as_i64)
            .is_none_or(|pref| pref >= 0)
    } else {
        true
    };

    let format_headers = extract_http_headers(fmt.get("http_headers"));
    let headers = if !format_headers.is_empty() {
        format_headers
    } else {
        root_headers.to_vec()
    };

    let available_at = json_f64(fmt.get("available_at")).filter(|&v| v > 0.0);

    Some(FormatCandidate {
        url: url.to_string(),
        itag,
        mime_type,
        ext: normalized_ext,
        audio_codec,
        video_codec,
        has_audio,
        has_video,
        bitrate_kbps,
        content_length,
        height,
        fps,
        quality_label: format_note,
        headers,
        is_direct_http,
        is_default_audio_track,
        is_drc,
        available_at,
    })
}

/// Detects installed JavaScript runtimes supported by `yt-dlp --js-runtimes`
/// (`deno`, `node`, `bun`, `quickjs`) so YouTube signature/n-challenge solving
/// works out-of-the-box even when `deno` is not installed.
fn detect_js_runtimes() -> Vec<&'static str> {
    let candidates: [(&str, &[&str]); 4] = [
        ("deno", &["deno"]),
        ("node", &["node", "nodejs"]),
        ("bun", &["bun"]),
        ("quickjs", &["qjs", "quickjs"]),
    ];

    let mut found = Vec::new();
    for (runtime_name, binaries) in candidates {
        if binaries.iter().any(|bin| command_in_path(bin)) {
            found.push(runtime_name);
        }
    }
    found
}

fn command_in_path(bin_name: &str) -> bool {
    let exec_name = if cfg!(windows) {
        format!("{bin_name}.exe")
    } else {
        bin_name.to_string()
    };

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() && is_executable_file(&dir.join(&exec_name)) {
                return true;
            }
        }
    }

    for dir in common_ytdlp_dirs() {
        if is_executable_file(&dir.join(&exec_name)) {
            return true;
        }
    }

    false
}

/// Computes how long to wait before a format's `available_at` epoch timestamp becomes active.
fn available_at_wait_duration(available_at: Option<f64>, now_unix_secs: f64) -> Option<Duration> {
    let target = available_at?;
    if !target.is_finite() || target <= now_unix_secs {
        return None;
    }
    let delta = (target - now_unix_secs + AVAILABLE_AT_SAFETY_MARGIN_SECS)
        .clamp(0.0, MAX_AVAILABLE_AT_WAIT_SECS);
    if delta > 0.05 {
        Some(Duration::from_secs_f64(delta))
    } else {
        None
    }
}

/// Performs a lightweight 2-byte `Range: bytes=0-1` probe on a resolved audio stream URL
/// so stale/403/SABR-blocked URLs are rejected immediately instead of poisoning [`StreamCache`].
pub async fn probe_stream_url(http: &reqwest::Client, stream: &ResolvedStream) -> Result<(), u16> {
    let is_hls = stream.ext == "m3u8" || stream.mime_type.to_ascii_lowercase().contains("mpegurl");
    let mut req = http
        .get(&stream.audio_url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if !is_hls {
        req = req.header(reqwest::header::RANGE, "bytes=0-1");
    }
    for (k, v) in &stream.headers {
        req = req.header(k.as_str(), v.as_str());
    }

    match timeout(STREAM_PROBE_TIMEOUT, req.send()).await {
        Ok(Ok(resp)) => {
            let status = resp.status();
            if !status.is_success() {
                return Err(status.as_u16());
            }
            if let Some(ct) = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
            {
                let lower = ct.to_ascii_lowercase();
                if is_hls {
                    if lower.contains("html") || lower.contains("json") {
                        return Err(415);
                    }
                } else if lower.starts_with("text/")
                    || lower.contains("mpegurl")
                    || lower.contains("dash+xml")
                    || lower.contains("html")
                    || lower.contains("json")
                    || lower.contains("xml")
                {
                    return Err(415);
                }
            }
            if is_hls {
                // Verify an actual media segment inside the HLS playlist returns 2xx (not 403),
                // following master playlists (`#EXT-X-MEDIA:TYPE=AUDIO`) when needed.
                let mut playlist_url = stream.audio_url.clone();
                let mut text = timeout(STREAM_PROBE_TIMEOUT, resp.text())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();

                if (text.contains("#EXT-X-STREAM-INF:") || text.contains("#EXT-X-MEDIA:"))
                    && let Some(audio_playlist_url) =
                        select_hls_master_audio_uri_for_probe(&text, &playlist_url)
                {
                    let mut media_req = http
                        .get(&audio_playlist_url)
                        .header(reqwest::header::ACCEPT_ENCODING, "identity");
                    for (k, v) in &stream.headers {
                        media_req = media_req.header(k.as_str(), v.as_str());
                    }
                    match timeout(STREAM_PROBE_TIMEOUT, media_req.send()).await {
                        Ok(Ok(media_resp)) if media_resp.status().is_success() => {
                            playlist_url = audio_playlist_url;
                            text = timeout(STREAM_PROBE_TIMEOUT, media_resp.text())
                                .await
                                .ok()
                                .and_then(Result::ok)
                                .unwrap_or_default();
                        }
                        Ok(Ok(media_resp)) => return Err(media_resp.status().as_u16()),
                        _ => return Err(0),
                    }
                }

                if let Some(seg_url) = first_hls_segment_url(&text, &playlist_url) {
                    let mut seg_req = http
                        .get(&seg_url)
                        .header(reqwest::header::RANGE, "bytes=0-1")
                        .header(reqwest::header::ACCEPT_ENCODING, "identity");
                    for (k, v) in &stream.headers {
                        seg_req = seg_req.header(k.as_str(), v.as_str());
                    }
                    match timeout(STREAM_PROBE_TIMEOUT, seg_req.send()).await {
                        Ok(Ok(seg_resp)) if seg_resp.status().is_success() => return Ok(()),
                        Ok(Ok(seg_resp)) => return Err(seg_resp.status().as_u16()),
                        _ => return Err(0),
                    }
                }
                return Err(415);
            }
            Ok(())
        }
        Ok(Err(_)) | Err(_) => Err(0),
    }
}

fn select_hls_master_audio_uri_for_probe(master_text: &str, master_url: &str) -> Option<String> {
    let mut best_audio: Option<(u8, String)> = None;
    for line in master_text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#EXT-X-MEDIA:") || !trimmed.contains("TYPE=AUDIO") {
            continue;
        }
        let Some(uri_start) = trimmed.find("URI=\"") else {
            continue;
        };
        let rest = &trimmed[uri_start + 5..];
        let Some(uri_end) = rest.find('"') else {
            continue;
        };
        let raw_uri = rest[..uri_end].trim();
        let uri = if raw_uri.starts_with("http://") || raw_uri.starts_with("https://") {
            raw_uri.to_string()
        } else {
            reqwest::Url::parse(master_url)
                .ok()
                .and_then(|b| b.join(raw_uri).ok())
                .map(|u| u.to_string())
                .unwrap_or_else(|| raw_uri.to_string())
        };
        let score = u8::from(uri.contains("/itag/234/")) * 4
            + u8::from(trimmed.contains("DEFAULT=YES")) * 2
            + u8::from(trimmed.contains("AUTOSELECT=YES"));
        if best_audio.as_ref().is_none_or(|(s, _)| score > *s) {
            best_audio = Some((score, uri));
        }
    }
    if let Some((_, uri)) = best_audio {
        return Some(uri);
    }
    first_hls_segment_url(master_text, master_url)
}

fn first_hls_segment_url(playlist_text: &str, base_url: &str) -> Option<String> {
    for raw in playlist_text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("http://") || line.starts_with("https://") {
            return Some(line.to_string());
        }
        if let Ok(base) = reqwest::Url::parse(base_url)
            && let Ok(joined) = base.join(line)
        {
            return Some(joined.to_string());
        }
    }
    None
}

/// Returns the official standalone `yt-dlp` GitHub Releases URL for the current OS & architecture.
fn managed_ytdlp_download_url() -> Option<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux")
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64")
    }
    #[cfg(target_os = "macos")]
    {
        Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos")
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe")
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_arm64.exe")
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        target_os = "macos",
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
    )))]
    {
        None
    }
}

/// Returns the managed `yt-dlp` path inside `bin_dir`.
pub fn managed_ytdlp_path(bin_dir: &Path) -> PathBuf {
    bin_dir.join(ytdlp_binary_name())
}

/// Downloads the latest official standalone `yt-dlp` binary atomically into `bin_dir`.
/// Serialized process-wide so concurrent playback requests share a single download.
pub async fn download_managed_ytdlp(http: &reqwest::Client, bin_dir: &Path) -> CoreResult<PathBuf> {
    static DOWNLOAD_LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    let _guard = DOWNLOAD_LOCK
        .get_or_init(|| AsyncMutex::new(()))
        .lock()
        .await;

    let url = managed_ytdlp_download_url().ok_or_else(|| {
        CoreError::Stream("automatic yt-dlp download is not supported on this platform".into())
    })?;

    std::fs::create_dir_all(bin_dir)?;
    let target = managed_ytdlp_path(bin_dir);
    let tmp = bin_dir.join(format!(
        "{}.tmp.{}",
        ytdlp_binary_name(),
        uuid::Uuid::new_v4()
    ));

    tracing::info!(url, target = %target.display(), "downloading latest managed yt-dlp binary");

    let resp = timeout(YTDLP_DOWNLOAD_TIMEOUT, http.get(url).send())
        .await
        .map_err(|_| CoreError::Stream("timed out downloading yt-dlp".into()))??;
    if !resp.status().is_success() {
        return Err(CoreError::Stream(format!(
            "failed to download yt-dlp (HTTP {})",
            resp.status().as_u16()
        )));
    }
    let bytes = timeout(YTDLP_DOWNLOAD_TIMEOUT, resp.bytes())
        .await
        .map_err(|_| CoreError::Stream("timed out reading yt-dlp download".into()))??;
    if bytes.len() < 1_000_000 {
        return Err(CoreError::Stream(
            "downloaded yt-dlp binary appeared truncated".into(),
        ));
    }

    std::fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }

    if probe_ytdlp_version(&tmp).await.is_none() {
        let _ = std::fs::remove_file(&tmp);
        return Err(CoreError::Stream(
            "downloaded yt-dlp binary failed self-check".into(),
        ));
    }

    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(CoreError::Io(err));
    }

    Ok(target)
}

/// Resolves a playable [`ResolvedStream`] via `yt-dlp -J --no-playlist --no-warnings`.
///
/// When `cookie_header` is provided, an authenticated request is attempted first using a
/// short-lived `0o600` Netscape cookie file. If that fails for a non-network reason (such as
/// expired cookies or account-specific restrictions), the resolver retries once anonymously.
pub async fn resolve_via_ytdlp(
    ytdlp: &Path,
    video_id: &str,
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
    cookie_header: Option<&str>,
    temp_dir: &Path,
) -> CoreResult<ResolvedStream> {
    let clean_id = video_id.trim();
    if clean_id.is_empty() || clean_id.chars().any(char::is_whitespace) {
        return Err(CoreError::Stream("invalid video id".into()));
    }

    let watch_url = format!("https://music.youtube.com/watch?v={clean_id}");
    let clean_cookie = cookie_header.map(str::trim).filter(|s| !s.is_empty());

    let mut tried_cookies = false;
    loop {
        let cookie_guard = if !tried_cookies {
            match clean_cookie {
                Some(header) => {
                    tried_cookies = true;
                    match write_netscape_cookies_file(header, temp_dir) {
                        Ok(guard) => Some(guard),
                        Err(err) => {
                            tracing::warn!(
                                video_id = clean_id,
                                error = %err,
                                "failed to prepare temporary cookies file; proceeding anonymously"
                            );
                            None
                        }
                    }
                }
                None => None,
            }
        } else {
            None
        };

        let used_cookies = cookie_guard.is_some();
        let attempt = run_ytdlp_json_attempt(
            ytdlp,
            &watch_url,
            cookie_guard.as_ref().map(TempCookieFile::path),
            audio_quality,
            video_quality,
            want_video,
        )
        .await;
        drop(cookie_guard);

        match attempt {
            Ok(stream) => return Ok(stream),
            Err(AttemptFailure::Fatal(err)) => return Err(err),
            Err(AttemptFailure::Retryable(err)) if used_cookies => {
                tracing::warn!(
                    video_id = clean_id,
                    error = %err,
                    "authenticated yt-dlp resolution failed with non-network error; retrying anonymously"
                );
            }
            Err(AttemptFailure::Retryable(err)) => return Err(err),
        }
    }
}

enum AttemptFailure {
    /// Network or binary execution failure where retrying anonymously will not help.
    Fatal(CoreError),
    /// Non-network extraction/auth failure where a single anonymous retry may succeed.
    Retryable(CoreError),
}

async fn run_ytdlp_json_attempt(
    ytdlp: &Path,
    watch_url: &str,
    cookies_path: Option<&Path>,
    audio_quality: AudioQuality,
    video_quality: VideoQuality,
    want_video: bool,
) -> Result<ResolvedStream, AttemptFailure> {
    let runtimes = detect_js_runtimes();
    let mut use_js_runtimes = !runtimes.is_empty();

    let output = loop {
        let mut cmd = build_ytdlp_command(ytdlp);
        cmd.args(["-J", "--no-playlist", "--no-warnings"]);
        if use_js_runtimes {
            for rt in &runtimes {
                cmd.arg("--js-runtimes").arg(rt);
            }
        }
        if let Some(path) = cookies_path {
            cmd.arg("--cookies").arg(path);
        }
        cmd.arg("--")
            .arg(watch_url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let out = match timeout(YTDLP_RESOLVE_TIMEOUT, cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(io_err)) => return Err(AttemptFailure::Fatal(CoreError::Io(io_err))),
            Err(_) => {
                return Err(AttemptFailure::Fatal(CoreError::Stream(
                    "yt-dlp stream resolution timed out".into(),
                )));
            }
        };

        if !out.status.success() && use_js_runtimes {
            let stderr_low = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
            if stderr_low.contains("no such option: --js-runtimes")
                || stderr_low.contains("unrecognized arguments: --js-runtimes")
            {
                use_js_runtimes = false;
                continue;
            }
        }
        break out;
    };

    if !output.status.success() {
        let stderr = summarize_stderr(&output.stderr);
        let msg = if stderr.is_empty() {
            format!("yt-dlp exited with status {}", output.status)
        } else {
            format!("yt-dlp failed: {stderr}")
        };
        let err = CoreError::Stream(msg);
        return if is_likely_network_error(&stderr) {
            Err(AttemptFailure::Fatal(err))
        } else {
            Err(AttemptFailure::Retryable(err))
        };
    }

    let info_json: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| AttemptFailure::Retryable(CoreError::Json(e)))?;

    let (stream, available_at) = extract_from_ytdlp_json_with_availability(
        &info_json,
        audio_quality,
        video_quality,
        want_video,
    )
    .ok_or_else(|| {
        AttemptFailure::Retryable(CoreError::Stream(
            "yt-dlp returned no usable playable formats".into(),
        ))
    })?;

    // YouTube's sefc=1 streams return HTTP 403 until `available_at` (typically ~5s after extraction).
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    if let Some(wait) = available_at_wait_duration(available_at, now_unix) {
        tracing::debug!(
            wait_ms = wait.as_millis(),
            "waiting for YouTube stream available_at window before playback"
        );
        tokio::time::sleep(wait).await;
    }

    Ok(stream)
}

fn build_ytdlp_command(ytdlp: &Path) -> Command {
    let mut cmd = Command::new(ytdlp);
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn is_likely_network_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    const NETWORK_MARKERS: &[&str] = &[
        "timed out",
        "timeout",
        "connection refused",
        "connection reset",
        "connection aborted",
        "connectionerror",
        "network is unreachable",
        "no route to host",
        "name or service not known",
        "temporary failure in name resolution",
        "failed to resolve",
        "nameresolutionerror",
        "getaddrinfo failed",
        "nodename nor servname provided",
        "could not resolve host",
        "socket.gaierror",
        "failed to establish a new connection",
        "max retries exceeded",
        "remote end closed connection",
        "unable to connect to proxy",
        "proxyerror",
        "sslerror",
        "certificate verify failed",
        "transport error",
    ];
    NETWORK_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn summarize_stderr(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let joined = lines
        .iter()
        .rev()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ");
    if joined.len() > 400 {
        let mut end = 400;
        while !joined.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &joined[..end])
    } else {
        joined
    }
}

// ---------------------------------------------------------------------------
// Short-Lived StreamCache
// ---------------------------------------------------------------------------

/// Composite lookup key for [`StreamCache`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheKey {
    pub video_id: String,
    pub audio_quality: AudioQuality,
    pub video_quality: VideoQuality,
    pub want_video: bool,
}

impl CacheKey {
    pub fn new(
        video_id: impl Into<String>,
        audio_quality: AudioQuality,
        video_quality: VideoQuality,
        want_video: bool,
    ) -> Self {
        Self {
            video_id: video_id.into(),
            audio_quality,
            video_quality,
            want_video,
        }
    }
}

impl Hash for CacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.video_id.hash(state);
        audio_quality_discriminant(self.audio_quality).hash(state);
        video_quality_discriminant(self.video_quality).hash(state);
        self.want_video.hash(state);
    }
}

fn audio_quality_discriminant(quality: AudioQuality) -> u8 {
    match quality {
        AudioQuality::Low => 0,
        AudioQuality::Normal => 1,
        AudioQuality::High => 2,
    }
}

fn video_quality_discriminant(quality: VideoQuality) -> u8 {
    match quality {
        VideoQuality::Auto => 0,
        VideoQuality::P4320 => 1,
        VideoQuality::P2880 => 2,
        VideoQuality::P2160 => 3,
        VideoQuality::P1440 => 4,
        VideoQuality::P1080 => 5,
        VideoQuality::P720 => 6,
        VideoQuality::P480 => 7,
        VideoQuality::P360 => 8,
        VideoQuality::P240 => 9,
        VideoQuality::P144 => 10,
    }
}

/// Thread-safe short-lived in-memory cache of resolved stream URLs.
#[derive(Debug, Clone)]
pub struct StreamCache {
    entries: std::sync::Arc<RwLock<HashMap<CacheKey, (Instant, ResolvedStream)>>>,
    ttl: Duration,
}

impl Default for StreamCache {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamCache {
    /// Creates a new cache with the default 20-minute TTL.
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_STREAM_CACHE_TTL)
    }

    /// Creates a new cache with a custom expiration duration.
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            entries: std::sync::Arc::new(RwLock::new(HashMap::new())),
            ttl,
        }
    }

    /// Returns the configured time-to-live for cached entries.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Retrieves a cached stream if present and not expired.
    pub async fn get(&self, key: &CacheKey) -> Option<ResolvedStream> {
        let now = Instant::now();
        let expired = {
            let guard = self.entries.read().await;
            match guard.get(key) {
                Some((inserted_at, stream)) => {
                    if now.saturating_duration_since(*inserted_at) < self.ttl {
                        return Some(stream.clone());
                    }
                    true
                }
                None => false,
            }
        };

        if expired {
            let mut guard = self.entries.write().await;
            if let Some((inserted_at, _)) = guard.get(key)
                && Instant::now().saturating_duration_since(*inserted_at) >= self.ttl
            {
                guard.remove(key);
            }
        }

        None
    }

    /// Inserts or refreshes a resolved stream in the cache.
    pub async fn insert(&self, key: CacheKey, stream: ResolvedStream) {
        let now = Instant::now();
        let mut guard = self.entries.write().await;
        if guard.len() >= CACHE_PRUNE_THRESHOLD {
            let ttl = self.ttl;
            guard.retain(|_, (inserted_at, _)| now.saturating_duration_since(*inserted_at) < ttl);
        }
        guard.insert(key, (now, stream));
    }

    /// Removes all cached entries associated with `video_id` across all quality variants.
    pub async fn invalidate(&self, video_id: &str) {
        let mut guard = self.entries.write().await;
        guard.retain(|key, _| key.video_id != video_id);
    }

    /// Clears all cached entries.
    pub async fn clear(&self) {
        let mut guard = self.entries.write().await;
        guard.clear();
    }

    /// Returns the current number of stored entries (including any not yet pruned).
    pub async fn len(&self) -> usize {
        self.entries.read().await.len()
    }

    /// Returns `true` when the cache contains no entries.
    pub async fn is_empty(&self) -> bool {
        self.entries.read().await.is_empty()
    }
}

// ---------------------------------------------------------------------------
// MIME, Codec & JSON Parsing Helpers
// ---------------------------------------------------------------------------

fn parse_base_mime(raw: &str) -> String {
    raw.split(';')
        .next()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn extract_codecs_param(raw_mime: &str) -> Vec<String> {
    for param in raw_mime.split(';').skip(1) {
        let trimmed = param.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("codecs") {
            let unquoted = val.trim().trim_matches(|c| c == '"' || c == '\'');
            return unquoted
                .split(',')
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect();
        }
    }
    Vec::new()
}

fn is_video_codec_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.starts_with("avc")
        || lower.starts_with("h264")
        || lower.starts_with("vp9")
        || lower.starts_with("vp09")
        || lower.starts_with("vp8")
        || lower.starts_with("av01")
        || lower.starts_with("av1")
        || lower.starts_with("hev1")
        || lower.starts_with("hvc1")
        || lower.starts_with("hevc")
}

fn is_audio_codec_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.starts_with("opus")
        || lower.starts_with("mp4a")
        || lower.starts_with("aac")
        || lower.starts_with("vorbis")
        || lower.starts_with("flac")
        || lower.starts_with("mp3")
        || lower.starts_with("ec-3")
        || lower.starts_with("ac-3")
        || lower.starts_with("alac")
}

fn normalize_audio_codec(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("opus") {
        "opus".into()
    } else if lower.starts_with("mp4a.40") || lower.starts_with("aac") || lower == "mp4a" {
        "aac".into()
    } else if lower.starts_with("mp4a") {
        "mp4a".into()
    } else if lower.starts_with("vorbis") {
        "vorbis".into()
    } else if lower.starts_with("flac") {
        "flac".into()
    } else if lower.starts_with("mp3") || lower.starts_with("mp4a.69") {
        "mp3".into()
    } else if lower.starts_with("ec-3") || lower == "eac3" {
        "eac3".into()
    } else if lower.starts_with("ac-3") || lower == "ac3" {
        "ac3".into()
    } else {
        lower.split('.').next().unwrap_or("unknown").to_string()
    }
}

fn normalize_video_codec(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("avc") || lower.starts_with("h264") {
        "h264".into()
    } else if lower.starts_with("vp9") || lower.starts_with("vp09") {
        "vp9".into()
    } else if lower.starts_with("av01") || lower.starts_with("av1") {
        "av1".into()
    } else if lower.starts_with("hev1") || lower.starts_with("hvc1") || lower.starts_with("hevc") {
        "hevc".into()
    } else if lower.starts_with("vp8") {
        "vp8".into()
    } else {
        lower.split('.').next().unwrap_or("unknown").to_string()
    }
}

fn infer_audio_codec(mime_type: &str, ext: &str) -> &'static str {
    match (mime_type, ext) {
        ("audio/webm" | "audio/opus", _) | (_, "opus") => "opus",
        ("audio/mp4" | "audio/m4a" | "audio/aac", _) | (_, "m4a" | "aac") => "aac",
        ("audio/ogg", _) | (_, "ogg") => "vorbis",
        ("audio/mpeg", _) | (_, "mp3") => "mp3",
        ("audio/flac", _) | (_, "flac") => "flac",
        ("video/mp4", _) | (_, "mp4") => "aac",
        ("video/webm", _) | (_, "webm") => "opus",
        _ => "unknown",
    }
}

fn ext_from_mime(mime_base: &str, is_audio_only: bool) -> &'static str {
    match mime_base {
        "audio/webm" | "video/webm" => "webm",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        "video/mp4" => {
            if is_audio_only {
                "m4a"
            } else {
                "mp4"
            }
        }
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/flac" => "flac",
        "video/3gpp" => "3gp",
        _ if is_audio_only => "m4a",
        _ => "mp4",
    }
}

fn mime_from_ext(ext: &str, is_audio_only: bool) -> &'static str {
    match (ext, is_audio_only) {
        ("webm", true) => "audio/webm",
        ("webm", false) => "video/webm",
        ("m4a" | "aac", _) | ("mp4", true) => "audio/mp4",
        ("mp4", false) => "video/mp4",
        ("ogg" | "opus", _) => "audio/ogg",
        ("mp3", _) => "audio/mpeg",
        ("flac", _) => "audio/flac",
        ("wav", _) => "audio/wav",
        ("3gp", _) => "video/3gpp",
        (_, true) => "audio/mp4",
        (_, false) => "video/mp4",
    }
}

fn extract_http_headers(val: Option<&Value>) -> Vec<(String, String)> {
    let Some(map) = val.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut headers: Vec<(String, String)> = map
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    headers.sort_by(|a, b| a.0.cmp(&b.0));
    headers
}

fn bps_to_kbps(bps: u64) -> u32 {
    ((bps.saturating_add(500)) / 1000).max(1) as u32
}

fn json_u64(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(f) = v.as_f64()
        && f.is_finite()
        && f >= 0.0
    {
        return Some(f.round() as u64);
    }
    v.as_str()?.trim().parse::<u64>().ok()
}

fn json_u32(val: Option<&Value>) -> Option<u32> {
    json_u64(val).and_then(|n| u32::try_from(n).ok())
}

fn json_f64(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if let Some(f) = v.as_f64()
        && f.is_finite()
    {
        return Some(f);
    }
    v.as_str()?.trim().parse::<f64>().ok()
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_player_json() -> Value {
        json!({
            "playabilityStatus": {
                "status": "OK"
            },
            "streamingData": {
                "formats": [
                    {
                        "itag": 18,
                        "url": "https://cdn.example/muxed-360.mp4",
                        "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
                        "bitrate": 520000,
                        "width": 640,
                        "height": 360,
                        "qualityLabel": "360p",
                        "contentLength": "9876543"
                    }
                ],
                "adaptiveFormats": [
                    {
                        "itag": 249,
                        "url": "https://cdn.example/audio-50.webm",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 50000,
                        "bitrate": 54000,
                        "contentLength": "1100000"
                    },
                    {
                        "itag": 250,
                        "url": "https://cdn.example/audio-70.webm",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 70000,
                        "bitrate": 74000,
                        "contentLength": "1500000"
                    },
                    {
                        "itag": 140,
                        "url": "https://cdn.example/audio-128.m4a",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "bitrate": 130000,
                        "contentLength": "2800000"
                    },
                    {
                        "itag": 251,
                        "url": "https://cdn.example/audio-160.webm",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 160000,
                        "bitrate": 165000,
                        "contentLength": "3400000"
                    },
                    {
                        "itag": 136,
                        "url": "https://cdn.example/video-720-h264.mp4",
                        "mimeType": "video/mp4; codecs=\"avc1.4d401f\"",
                        "bitrate": 1500000,
                        "width": 1280,
                        "height": 720,
                        "fps": 30,
                        "qualityLabel": "720p"
                    },
                    {
                        "itag": 248,
                        "url": "https://cdn.example/video-1080-vp9.webm",
                        "mimeType": "video/webm; codecs=\"vp9\"",
                        "bitrate": 2400000,
                        "width": 1920,
                        "height": 1080,
                        "fps": 30,
                        "qualityLabel": "1080p"
                    },
                    {
                        "itag": 137,
                        "url": "https://cdn.example/video-1080-h264.mp4",
                        "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                        "bitrate": 2200000,
                        "width": 1920,
                        "height": 1080,
                        "fps": 30,
                        "qualityLabel": "1080p"
                    },
                    {
                        "itag": 313,
                        "url": "https://cdn.example/video-2160-vp9.webm",
                        "mimeType": "video/webm; codecs=\"vp9\"",
                        "bitrate": 12000000,
                        "width": 3840,
                        "height": 2160,
                        "fps": 30,
                        "qualityLabel": "2160p"
                    }
                ]
            }
        })
    }

    #[test]
    fn extract_player_audio_quality_tiers() {
        let player = sample_player_json();

        let high = extract_from_player_json(&player, AudioQuality::High, VideoQuality::Auto, false)
            .expect("high stream");
        assert_eq!(high.audio_url, "https://cdn.example/audio-160.webm");
        assert_eq!(high.mime_type, "audio/webm");
        assert_eq!(high.codec, "opus");
        assert_eq!(high.ext, "webm");
        assert_eq!(high.bitrate_kbps, Some(160));
        assert_eq!(high.content_length, Some(3_400_000));
        assert_eq!(high.video_url, None);
        assert_eq!(high.video_quality_label, None);
        assert!(!high.is_local);

        let normal =
            extract_from_player_json(&player, AudioQuality::Normal, VideoQuality::Auto, false)
                .expect("normal stream");
        assert_eq!(normal.audio_url, "https://cdn.example/audio-128.m4a");
        assert_eq!(normal.mime_type, "audio/mp4");
        assert_eq!(normal.codec, "aac");
        assert_eq!(normal.ext, "m4a");
        assert_eq!(normal.bitrate_kbps, Some(129));

        let low = extract_from_player_json(&player, AudioQuality::Low, VideoQuality::Auto, false)
            .expect("low stream");
        assert_eq!(low.audio_url, "https://cdn.example/audio-50.webm");
        assert_eq!(low.bitrate_kbps, Some(50));
    }

    #[test]
    fn extract_player_video_quality_cap_and_codec_preference() {
        let player = sample_player_json();

        // 1080p cap prefers H.264 MP4 over VP9 WebM at the same height.
        let p1080 =
            extract_from_player_json(&player, AudioQuality::High, VideoQuality::P1080, true)
                .expect("1080p stream");
        assert_eq!(
            p1080.video_url.as_deref(),
            Some("https://cdn.example/video-1080-h264.mp4")
        );
        assert_eq!(p1080.video_quality_label.as_deref(), Some("1080p"));

        // 720p cap excludes 1080p and 2160p formats.
        let p720 = extract_from_player_json(&player, AudioQuality::High, VideoQuality::P720, true)
            .expect("720p stream");
        assert_eq!(
            p720.video_url.as_deref(),
            Some("https://cdn.example/video-720-h264.mp4")
        );
        assert_eq!(p720.video_quality_label.as_deref(), Some("720p"));

        // Auto falls back to VP9 when 2160p is only available in VP9.
        let auto = extract_from_player_json(&player, AudioQuality::High, VideoQuality::Auto, true)
            .expect("auto stream");
        assert_eq!(
            auto.video_url.as_deref(),
            Some("https://cdn.example/video-2160-vp9.webm")
        );
        assert_eq!(auto.video_quality_label.as_deref(), Some("2160p"));
    }

    #[test]
    fn extract_player_skips_ciphered_formats_and_checks_playability() {
        let cipher_only = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "signatureCipher": "s=abc&sp=sig&url=https%3A%2F%2Fcdn.example%2Fciphered",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000
                    },
                    {
                        "itag": 140,
                        "cipher": "s=def&sp=sig&url=https%3A%2F%2Fcdn.example%2Fciphered2",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 128000
                    }
                ]
            }
        });
        assert!(
            extract_from_player_json(&cipher_only, AudioQuality::High, VideoQuality::Auto, false)
                .is_none()
        );

        let unplayable = json!({
            "playabilityStatus": { "status": "LOGIN_REQUIRED" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "url": "https://cdn.example/audio-160.webm",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000
                    }
                ]
            }
        });
        assert!(
            extract_from_player_json(&unplayable, AudioQuality::High, VideoQuality::Auto, false)
                .is_none()
        );
    }

    #[test]
    fn extract_player_falls_back_to_muxed_formats() {
        let muxed_only = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "signatureCipher": "s=abc&url=https%3A%2F%2Fcdn.example%2Fciphered",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000
                    }
                ],
                "formats": [
                    {
                        "itag": 18,
                        "url": "https://cdn.example/muxed-360.mp4",
                        "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
                        "bitrate": 520000,
                        "height": 360,
                        "qualityLabel": "360p"
                    }
                ]
            }
        });

        let stream =
            extract_from_player_json(&muxed_only, AudioQuality::High, VideoQuality::P720, true)
                .expect("muxed fallback");
        assert_eq!(stream.audio_url, "https://cdn.example/muxed-360.mp4");
        assert_eq!(
            stream.video_url.as_deref(),
            Some("https://cdn.example/muxed-360.mp4")
        );
        assert_eq!(stream.mime_type, "video/mp4");
        assert_eq!(stream.codec, "aac");
        assert_eq!(stream.ext, "mp4");
        assert_eq!(stream.video_quality_label.as_deref(), Some("360p"));
    }

    #[test]
    fn extract_ytdlp_json_selects_streams_and_captures_headers() {
        let info = json!({
            "formats": [
                {
                    "format_id": "sb0",
                    "url": "https://cdn.example/storyboard.mhtml",
                    "ext": "mhtml",
                    "protocol": "mhtml",
                    "vcodec": "images",
                    "acodec": "none"
                },
                {
                    "format_id": "251",
                    "url": "https://cdn.example/ytdlp-opus.webm",
                    "ext": "webm",
                    "protocol": "https",
                    "acodec": "opus",
                    "vcodec": "none",
                    "abr": 158.4,
                    "filesize": 3210000,
                    "http_headers": {
                        "User-Agent": "TestAgent/1.0",
                        "Accept": "*/*"
                    }
                },
                {
                    "format_id": "137",
                    "url": "https://cdn.example/ytdlp-1080.mp4",
                    "ext": "mp4",
                    "protocol": "https",
                    "acodec": "none",
                    "vcodec": "avc1.640028",
                    "height": 1080,
                    "fps": 30.0,
                    "vbr": 2100.0,
                    "format_note": "1080p"
                }
            ]
        });

        let stream = extract_from_ytdlp_json(&info, AudioQuality::High, VideoQuality::P1080, true)
            .expect("ytdlp stream");
        assert_eq!(stream.audio_url, "https://cdn.example/ytdlp-opus.webm");
        assert_eq!(
            stream.video_url.as_deref(),
            Some("https://cdn.example/ytdlp-1080.mp4")
        );
        assert_eq!(stream.video_quality_label.as_deref(), Some("1080p"));
        assert_eq!(stream.mime_type, "audio/webm");
        assert_eq!(stream.codec, "opus");
        assert_eq!(stream.ext, "webm");
        assert_eq!(stream.bitrate_kbps, Some(158));
        assert_eq!(stream.content_length, Some(3_210_000));
        assert_eq!(
            stream.headers,
            vec![
                ("Accept".to_string(), "*/*".to_string()),
                ("User-Agent".to_string(), "TestAgent/1.0".to_string()),
            ]
        );
    }

    #[test]
    fn download_format_selectors_match_spec() {
        assert_eq!(MUXED_FALLBACK_SELECTOR, "best[acodec!=none]/best");
        assert_eq!(
            format_selector_for(DownloadQuality::Best),
            "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio"
        );
        assert_eq!(
            format_selector_for(DownloadQuality::High),
            "bestaudio[abr<=160]/bestaudio"
        );
        assert_eq!(
            format_selector_for(DownloadQuality::Normal),
            "bestaudio[abr<=96]/bestaudio"
        );
    }

    #[test]
    fn temp_cookie_file_formats_netscape_and_cleans_up_on_drop() {
        let dir =
            std::env::temp_dir().join(format!("ytmusic-cookie-test-{}", uuid::Uuid::new_v4()));
        let guard = write_netscape_cookies_file(
            "SAPISID=abc123; __Secure-3PAPISID=tok==end; malformed",
            &dir,
        )
        .expect("cookie file created");

        let path = guard.path().to_path_buf();
        assert!(path.is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let content = std::fs::read_to_string(&path).expect("read cookie file");
        assert!(content.starts_with("# Netscape HTTP Cookie File\n"));
        assert!(content.contains(".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc123\n"));
        assert!(content.contains(".music.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc123\n"));
        assert!(content.contains(".youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PAPISID\ttok==end\n"));
        assert!(
            content.contains(".music.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PAPISID\ttok==end\n")
        );

        drop(guard);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stream_cache_insert_invalidate_ttl_and_clear() {
        let cache = StreamCache::with_ttl(Duration::from_secs(60));
        let sample = ResolvedStream {
            audio_url: "https://cdn.example/a.webm".into(),
            video_url: None,
            mime_type: "audio/webm".into(),
            codec: "opus".into(),
            ext: "webm".into(),
            bitrate_kbps: Some(160),
            content_length: Some(1024),
            video_quality_label: None,
            headers: Vec::new(),
            is_local: false,
            is_live: false,
        };

        let key_a_audio = CacheKey::new("vidA", AudioQuality::High, VideoQuality::Auto, false);
        let key_a_video = CacheKey::new("vidA", AudioQuality::High, VideoQuality::P1080, true);
        let key_b = CacheKey::new("vidB", AudioQuality::Normal, VideoQuality::Auto, false);

        cache.insert(key_a_audio.clone(), sample.clone()).await;
        cache.insert(key_a_video.clone(), sample.clone()).await;
        cache.insert(key_b.clone(), sample.clone()).await;

        assert_eq!(cache.get(&key_a_audio).await, Some(sample.clone()));
        assert_eq!(cache.get(&key_a_video).await, Some(sample.clone()));
        assert_eq!(cache.get(&key_b).await, Some(sample.clone()));

        cache.invalidate("vidA").await;
        assert_eq!(cache.get(&key_a_audio).await, None);
        assert_eq!(cache.get(&key_a_video).await, None);
        assert_eq!(cache.get(&key_b).await, Some(sample.clone()));

        cache.clear().await;
        assert!(cache.is_empty().await);

        // Verify TTL expiration.
        let short_cache = StreamCache::with_ttl(Duration::from_millis(25));
        short_cache.insert(key_b.clone(), sample).await;
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(short_cache.get(&key_b).await, None);
        assert!(short_cache.is_empty().await);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_via_ytdlp_retries_once_anonymously_on_non_network_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("ytmusic-ytdlp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let mock_bin = dir.join(ytdlp_binary_name());
        let counter_file = dir.join("calls.log");
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then\n\
               echo \"2026.03.15\"\n\
               exit 0\n\
             fi\n\
             echo \"$*\" >> \"{}\"\n\
             for arg in \"$@\"; do\n\
               if [ \"$arg\" = \"--cookies\" ]; then\n\
                 echo \"ERROR: [youtube] test123: HTTP Error 403: Forbidden\" >&2\n\
                 exit 1\n\
               fi\n\
             done\n\
             printf '{{\"formats\":[{{\"format_id\":\"251\",\"url\":\"https://cdn.example/anon.webm\",\"ext\":\"webm\",\"protocol\":\"https\",\"acodec\":\"opus\",\"vcodec\":\"none\",\"abr\":160,\"http_headers\":{{\"User-Agent\":\"Mock/1\"}}}}]}}'\n",
            counter_file.display()
        );
        std::fs::write(&mock_bin, script).unwrap();
        std::fs::set_permissions(&mock_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(find_ytdlp(&dir), Some(mock_bin.clone()));
        assert_eq!(
            probe_ytdlp_version(&mock_bin).await.as_deref(),
            Some("2026.03.15")
        );

        let stream = resolve_via_ytdlp(
            &mock_bin,
            "test123",
            AudioQuality::High,
            VideoQuality::Auto,
            false,
            Some("SAPISID=stale"),
            &dir,
        )
        .await
        .expect("anonymous retry should succeed");
        assert_eq!(stream.audio_url, "https://cdn.example/anon.webm");
        assert_eq!(
            stream.headers,
            vec![("User-Agent".to_string(), "Mock/1".to_string())]
        );

        let calls = std::fs::read_to_string(&counter_file).unwrap();
        assert_eq!(
            calls.lines().count(),
            2,
            "should attempt with cookies then once anonymously"
        );

        // Verify network errors do NOT trigger an anonymous retry.
        let net_bin = dir.join("yt-dlp-net");
        let net_log = dir.join("net_calls.log");
        let net_script = format!(
            "#!/bin/sh\n\
             echo \"$*\" >> \"{}\"\n\
             echo \"ERROR: Unable to download webpage: <urlopen error [Errno -3] Temporary failure in name resolution>\" >&2\n\
             exit 1\n",
            net_log.display()
        );
        std::fs::write(&net_bin, net_script).unwrap();
        std::fs::set_permissions(&net_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let err = resolve_via_ytdlp(
            &net_bin,
            "test123",
            AudioQuality::High,
            VideoQuality::Auto,
            false,
            Some("SAPISID=stale"),
            &dir,
        )
        .await
        .expect_err("network error should fail without retry");
        assert!(
            err.to_string()
                .contains("Temporary failure in name resolution")
        );
        let net_calls = std::fs::read_to_string(&net_log).unwrap();
        assert_eq!(net_calls.lines().count(), 1, "network error must not retry");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn available_at_extraction_and_wait_bounds() {
        let payload = json!({
            "formats": [
                {
                    "format_id": "251",
                    "url": "https://cdn.example/delayed.webm",
                    "ext": "webm",
                    "protocol": "https",
                    "acodec": "opus",
                    "vcodec": "none",
                    "abr": 146.0,
                    "available_at": 1_800_000_010
                }
            ]
        });

        let (stream, available_at) = extract_from_ytdlp_json_with_availability(
            &payload,
            AudioQuality::High,
            VideoQuality::Auto,
            false,
        )
        .expect("should parse format with available_at");
        assert_eq!(stream.audio_url, "https://cdn.example/delayed.webm");
        assert_eq!(available_at, Some(1_800_000_010.0));

        // Past or absent timestamps require no wait
        assert_eq!(available_at_wait_duration(None, 1_800_000_005.0), None);
        assert_eq!(
            available_at_wait_duration(Some(1_800_000_000.0), 1_800_000_005.0),
            None
        );

        // Future timestamp adds safety margin and caps at MAX_AVAILABLE_AT_WAIT_SECS
        let wait = available_at_wait_duration(available_at, 1_800_000_005.0).unwrap();
        assert!(wait.as_secs_f64() > 5.0 && wait.as_secs_f64() < 6.0);
        let capped = available_at_wait_duration(Some(1_800_000_500.0), 1_800_000_000.0).unwrap();
        assert!((capped.as_secs_f64() - MAX_AVAILABLE_AT_WAIT_SECS).abs() < 0.01);
    }

    #[test]
    fn live_hls_ytdlp_payload_sets_is_live_and_m3u8() {
        let payload = json!({
            "is_live": true,
            "live_status": "is_live",
            "formats": [
                {
                    "format_id": "233",
                    "url": "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/233/source/yt_live_broadcast/index.m3u8",
                    "ext": "mp4",
                    "protocol": "m3u8_native",
                    "acodec": "mp4a.40.2",
                    "vcodec": "none"
                },
                {
                    "format_id": "234",
                    "url": "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/source/yt_live_broadcast/index.m3u8",
                    "ext": "mp4",
                    "protocol": "m3u8_native",
                    "acodec": "mp4a.40.2",
                    "vcodec": "none"
                }
            ]
        });

        let stream =
            extract_from_ytdlp_json(&payload, AudioQuality::High, VideoQuality::Auto, false)
                .expect("live HLS audio stream should resolve");
        assert!(stream.is_live);
        assert_eq!(stream.ext, "m3u8");
        assert_eq!(stream.codec, "aac");
        assert!(stream.audio_url.contains("/itag/234/"));
        assert_eq!(stream.content_length, None);
    }
}

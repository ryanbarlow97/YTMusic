pub mod config;
pub mod downloads;
pub mod equaliser;
pub mod error;
pub mod innertube;
pub mod lyrics;
pub mod parse;
pub mod player_state;
pub mod plays;
pub mod sponsorblock;
pub mod storage;
pub mod streams;
pub mod types;

pub use config::{AppPaths, SecretStore, load_config, save_config};
pub use downloads::{
    DownloadManager, DownloadPersistence, DownloadResolver, ResolveStreamFn, collection_progress,
    humanize_download_error, safe_filename,
};
pub use equaliser::builtin_eq_presets;
pub use error::{CoreError, CoreResult};
pub use innertube::{ClientKind, InnertubeClient, compute_sapisidhash, extract_sapisid};
pub use lyrics::{
    MAX_LINE_UP_OFFSET_SECS, MAX_SYNC_OFFSET_SECS, MIN_LINE_UP_OFFSET_SECS, MIN_SYNC_OFFSET_SECS,
    SharedAlignment, active_line_index, clean_video_title, line_up_offset, line_up_video_offset,
    match_song_candidate, match_song_candidate_with_duration, nudge_offset, nudge_offset_wide,
    parts_between, place_lines, resolve_video_alignment, song_search_query,
};
pub use parse::{
    ParsedQueue, add_large_sleeve, best_thumbnail, kind_of_browse, light_source,
    parse_account_info, parse_accounts, parse_browse_page, parse_continuation,
    parse_playlist_options, parse_queue, parse_search_page, parse_suggestions, parse_timed_lyrics,
    picture_base, sized_picture,
};
pub use player_state::{
    AbLoop, PrevAction, QueueManager, Settler, SleepMode, SleepTick, SleepTimer, clock,
    duration_text, fold_search, is_podcast_play, is_podcast_track, normalize_playlist_id,
    parse_duration_str, parse_ytm_url, sized_thumb, track_from_item,
};
pub use plays::ReportedPlay;
pub use sponsorblock::{SponsorBlockResult, fetch_sponsorblock_skips};
pub use storage::{MAX_CACHED_PAGES, Storage};
pub use streams::{
    CacheKey, MUXED_FALLBACK_SELECTOR, StreamCache, TempCookieFile, download_managed_ytdlp,
    extract_from_player_json, extract_from_ytdlp_json, find_ytdlp, format_selector_for,
    managed_ytdlp_path, probe_stream_url, probe_ytdlp_version, resolve_via_ytdlp,
    write_netscape_cookies_file, ytdlp_binary_name,
};
pub use types::*;

impl DownloadPersistence for Storage {
    fn upsert_track(&self, track: &DownloadedTrack) -> CoreResult<()> {
        self.upsert_downloaded_track(track)
    }

    fn delete_track(&self, video_id: &str) -> CoreResult<()> {
        self.delete_downloaded_track(video_id)
    }

    fn upsert_collection(&self, collection: &DownloadedCollection) -> CoreResult<()> {
        self.upsert_downloaded_collection(collection)
    }

    fn delete_collection(&self, collection_id: &str) -> CoreResult<()> {
        self.delete_downloaded_collection(collection_id)
    }

    fn load_tracks(&self) -> CoreResult<Vec<DownloadedTrack>> {
        let (tracks, _) = self.load_downloads()?;
        Ok(tracks.into_values().collect())
    }

    fn load_collections(&self) -> CoreResult<Vec<DownloadedCollection>> {
        let (_, collections) = self.load_downloads()?;
        Ok(collections.into_values().collect())
    }
}

/// Options for multi-tier stream resolution.
#[derive(Debug, Clone, Copy)]
pub struct StreamResolveOptions<'a> {
    pub audio_quality: AudioQuality,
    pub bin_dir: &'a std::path::Path,
    pub temp_dir: &'a std::path::Path,
}

struct NotDirect {
    reason: String,
    /// Asking again would not help.
    for_good: bool,
}

async fn resolve_directly(
    client: &InnertubeClient,
    video_id: &str,
    audio_quality: AudioQuality,
) -> Result<ResolvedStream, NotDirect> {
    let not_yet = |reason: String| NotDirect {
        reason,
        for_good: false,
    };
    let _ = client.ensure_visitor_data().await;
    let answer = client
        .player(ClientKind::VisionOs, video_id, None, true)
        .await
        .map_err(|error| not_yet(error.to_string()))?;
    let Some(mut stream) = extract_from_player_json(&answer, audio_quality) else {
        let said = |key: &str| {
            answer
                .pointer(&format!("/playabilityStatus/{key}"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
        };
        return Err(NotDirect {
            reason: format!("{} {}", said("status"), said("reason")),
            for_good: said("status") == "UNPLAYABLE",
        });
    };
    if !stream
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
    {
        let agent = ClientKind::VisionOs.user_agent().to_string();
        stream.headers.push(("User-Agent".to_string(), agent));
    }
    probe_stream_url(client.http_client(), &stream)
        .await
        .map_err(|status| not_yet(format!("its address answers with {status}")))?;
    Ok(stream)
}

/// Multi-tier stream resolution helper combining direct Innertube `/player` (Tier 1)
/// with `yt-dlp` fallback (Tier 2) and short-lived TTL caching.
pub async fn resolve_stream_multi_tier(
    client: &InnertubeClient,
    cache: &StreamCache,
    video_id: &str,
    opts: StreamResolveOptions<'_>,
) -> CoreResult<ResolvedStream> {
    if client.is_offline() {
        return Err(CoreError::Offline);
    }

    let key = CacheKey::new(video_id, opts.audio_quality);
    if let Some(hit) = cache.get(&key).await {
        return Ok(hit);
    }

    let started = std::time::Instant::now();

    // Tier 1: Direct Innertube /player via VISIONOS (requires cached visitorData).
    // Resolves direct Opus/AAC audio, 1080p video, and 24/7 live HLS playlists in ~150 ms
    // with zero JS challenge or `available_at` ad warmup delay.
    // Always verify the returned URL with a lightweight Range / HLS-segment probe before
    // accepting or caching so restricted/age-gated/403 tracks fall through cleanly to Tier 2.
    // It is worth a second try, as the way around it takes seconds.
    for last_try in [false, true] {
        match resolve_directly(client, video_id, opts.audio_quality).await {
            Ok(stream) => {
                tracing::info!(
                    video_id,
                    tier = ClientKind::VisionOs.client_name(),
                    ext = %stream.ext,
                    codec = %stream.codec,
                    bitrate_kbps = ?stream.bitrate_kbps,
                    is_live = stream.is_live,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "resolved audio stream via Tier 1"
                );
                cache.insert(key, stream.clone()).await;
                return Ok(stream);
            }
            Err(NotDirect { reason, for_good }) => {
                tracing::info!(video_id, "no stream from YouTube itself: {reason}");
                if for_good || last_try {
                    break;
                }
                client.forget_visitor_data();
            }
        }
    }

    // Tier 2: yt-dlp fallback (managed binary in bin_dir first, then system PATH;
    // auto-downloads/updates the managed binary if missing or stale and returning 403).
    let cookie = client.cookie_header();
    let managed_path = managed_ytdlp_path(opts.bin_dir);
    let mut ytdlp = match find_ytdlp(opts.bin_dir) {
        Some(path) => path,
        None => download_managed_ytdlp(client.http_client(), opts.bin_dir).await?,
    };
    let mut tried_managed_refresh = false;

    loop {
        let resolved = resolve_via_ytdlp(
            &ytdlp,
            video_id,
            opts.audio_quality,
            cookie.as_deref(),
            opts.temp_dir,
        )
        .await;

        let failure_reason: Option<CoreError> = match resolved {
            Ok(stream) => match verify_resolved_stream(client.http_client(), &stream).await {
                Ok(()) => {
                    tracing::info!(
                        video_id,
                        tier = "yt-dlp",
                        ext = %stream.ext,
                        codec = %stream.codec,
                        bitrate_kbps = ?stream.bitrate_kbps,
                        is_live = stream.is_live,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "resolved audio stream via Tier 2"
                    );
                    cache.insert(key, stream.clone()).await;
                    return Ok(stream);
                }
                Err(status) => Some(CoreError::Stream(format!(
                    "resolved audio stream returned HTTP {status}"
                ))),
            },
            Err(err) => Some(err),
        };

        let err =
            failure_reason.unwrap_or_else(|| CoreError::Stream("stream resolution failed".into()));

        // If we hit 403 or extraction failure on a non-managed (or stale managed) yt-dlp binary,
        // fetch the latest official standalone yt-dlp into `opts.bin_dir` once and retry cleanly.
        let can_refresh = !tried_managed_refresh
            && (ytdlp != managed_path || managed_binary_is_older_than_day(&managed_path));
        if can_refresh {
            tried_managed_refresh = true;
            tracing::warn!(
                video_id,
                error = %err,
                ytdlp = %ytdlp.display(),
                "yt-dlp stream resolution/probe failed; downloading latest managed yt-dlp and retrying"
            );
            if let Ok(fresh) = download_managed_ytdlp(client.http_client(), opts.bin_dir).await {
                ytdlp = fresh;
                continue;
            }
        }

        return Err(err);
    }
}

async fn verify_resolved_stream(
    http: &reqwest::Client,
    stream: &ResolvedStream,
) -> Result<(), u16> {
    match probe_stream_url(http, stream).await {
        Ok(()) => Ok(()),
        Err(403) => {
            // Handle small clock skew around YouTube's `available_at` activation window.
            tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
            probe_stream_url(http, stream).await
        }
        Err(status) => Err(status),
    }
}

fn managed_binary_is_older_than_day(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return true;
    };
    let Ok(modified) = meta.modified() else {
        return true;
    };
    modified
        .elapsed()
        .map(|age| age > std::time::Duration::from_secs(24 * 3600))
        .unwrap_or(true)
}

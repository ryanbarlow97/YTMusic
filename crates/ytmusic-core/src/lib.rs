pub mod config;
pub mod downloads;
pub mod error;
pub mod innertube;
pub mod lyrics;
pub mod parse;
pub mod player_state;
pub mod storage;
pub mod streams;
pub mod types;

pub use config::{AppPaths, SecretStore, load_config, save_config};
pub use downloads::{
    DownloadManager, DownloadPersistence, DownloadResolver, ResolveStreamFn, collection_progress,
    humanize_download_error, safe_filename,
};
pub use error::{CoreError, CoreResult};
pub use innertube::{ClientKind, InnertubeClient, compute_sapisidhash, extract_sapisid};
pub use lyrics::{
    MAX_SYNC_OFFSET_SECS, MIN_SYNC_OFFSET_SECS, SponsorBlockResult, active_line_index,
    clean_video_title, fetch_sponsorblock_skips, line_up_offset, match_song_candidate,
    nudge_offset, parts_between, place_lines, song_search_query,
};
pub use parse::{
    ParsedQueue, best_thumbnail, kind_of_browse, parse_account_info, parse_browse_page,
    parse_continuation, parse_playlist_options, parse_queue, parse_search_page, parse_suggestions,
    parse_timed_lyrics,
};
pub use player_state::{
    AbLoop, PrevAction, QueueManager, Settler, SleepMode, SleepTick, SleepTimer, clock,
    duration_text, fast_endpoint, fold_search, is_podcast_play, is_podcast_track,
    normalize_playlist_id, parse_duration_str, parse_ytm_url, sized_thumb, track_from_item,
};
pub use storage::{MAX_CACHED_PAGES, Storage, builtin_eq_presets};
pub use streams::{
    CacheKey, MUXED_FALLBACK_SELECTOR, StreamCache, TempCookieFile, extract_from_player_json,
    extract_from_ytdlp_json, find_ytdlp, format_selector_for, probe_ytdlp_version,
    resolve_via_ytdlp, write_netscape_cookies_file, ytdlp_binary_name,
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
    pub video_quality: VideoQuality,
    pub want_video: bool,
    pub bin_dir: &'a std::path::Path,
    pub temp_dir: &'a std::path::Path,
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

    let key = CacheKey::new(
        video_id,
        opts.audio_quality,
        opts.video_quality,
        opts.want_video,
    );
    if let Some(hit) = cache.get(&key).await {
        return Ok(hit);
    }

    // Tier 1: Direct Innertube /player via ANDROID_VR then WEB_REMIX
    for (kind, anonymous) in [(ClientKind::AndroidVr, true), (ClientKind::WebRemix, false)] {
        if let Ok(json) = client.player(kind, video_id, None, anonymous).await
            && let Some(stream) = extract_from_player_json(
                &json,
                opts.audio_quality,
                opts.video_quality,
                opts.want_video,
            )
        {
            cache.insert(key, stream.clone()).await;
            return Ok(stream);
        }
    }

    // Tier 2: yt-dlp fallback (system or managed binary)
    let ytdlp = find_ytdlp(opts.bin_dir).ok_or_else(|| {
        CoreError::Stream(
            "Direct playback stream unavailable and yt-dlp was not found on this system.".into(),
        )
    })?;
    let cookie = client.cookie_header();
    let stream = resolve_via_ytdlp(
        &ytdlp,
        video_id,
        opts.audio_quality,
        opts.video_quality,
        opts.want_video,
        cookie.as_deref(),
        opts.temp_dir,
    )
    .await?;
    cache.insert(key, stream.clone()).await;
    Ok(stream)
}

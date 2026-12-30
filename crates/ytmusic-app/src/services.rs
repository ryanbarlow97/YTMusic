use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::sync::{Mutex, mpsc, watch};
use ytmusic_audio::{AudioEngine, AudioEvent, AudioSource};
use ytmusic_auth::{AuthCookies, DetectedBrowser};
use ytmusic_core::{
    AccountInfo, AppConfig, AppPaths, AudioQuality, CoreError, DownloadManager, DownloadQuality,
    DownloadSnapshot, InnertubeClient, Lyrics, Page, ParsedQueue, PlaylistOption, ResolvedStream,
    Route, SearchSuggestion, Segment, SponsorBlockResult, Storage, StreamCache,
    StreamResolveOptions, Track, VideoQuality, VideoType, fetch_sponsorblock_skips, find_ytdlp,
    match_song_candidate, parse_account_info, parse_browse_page, parse_continuation,
    parse_playlist_options, parse_queue, parse_search_page, parse_suggestions, parse_timed_lyrics,
    parts_between, place_lines, resolve_stream_multi_tier, song_search_query,
};
use ytmusic_integrations::{IntegrationEvent, IntegrationHandle};

/// Process-wide channel registry enabling `iced::Subscription::run_with` (which requires
/// `Hash + 'static` keys + function pointers) to stream events from live background engines.
pub struct LiveStreams {
    pub audio_rx: Mutex<Option<tokio::sync::broadcast::Receiver<AudioEvent>>>,
    pub downloads_rx: Mutex<Option<watch::Receiver<DownloadSnapshot>>>,
    pub integrations_rx: Mutex<Option<mpsc::UnboundedReceiver<IntegrationEvent>>>,
}

static LIVE_STREAMS: OnceLock<Arc<LiveStreams>> = OnceLock::new();

pub fn live_streams() -> Option<Arc<LiveStreams>> {
    LIVE_STREAMS.get().cloned()
}

/// Runtime backend services owned by `YtMusicApp`.
pub struct Services {
    pub paths: AppPaths,
    pub storage: Storage,
    pub client: InnertubeClient,
    pub stream_cache: StreamCache,
    pub downloads: DownloadManager,
    pub audio: AudioEngine,
    pub integrations: IntegrationHandle,
    pub http: reqwest::Client,
    pub detected_browsers: Vec<DetectedBrowser>,
}

impl Services {
    pub fn boot(config: &AppConfig) -> Result<Self, String> {
        let paths = AppPaths::resolve().map_err(|e| format!("failed to resolve app paths: {e}"))?;
        let storage = Storage::open(&paths.db_file())
            .map_err(|e| format!("failed to open SQLite database: {e}"))?;

        let saved_cookies = AuthCookies::load_from_keyring().map(|c| c.raw_header);
        let client = InnertubeClient::new(saved_cookies, config.downloads.offline_mode)
            .map_err(|e| format!("failed to initialize HTTP client: {e}"))?;
        let http = client.http_client().clone();
        let stream_cache = StreamCache::new();

        let dl_dir = config
            .downloads
            .directory
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| paths.default_downloads_dir());

        let resolver_client = client.clone();
        let resolver_cache = stream_cache.clone();
        let resolver_bin_dir = paths.bin_dir();
        let resolver_temp_dir = paths.cache_dir.clone();
        let resolver_fn: ytmusic_core::ResolveStreamFn =
            Arc::new(move |video_id: String, quality: DownloadQuality| {
                let c = resolver_client.clone();
                let sc = resolver_cache.clone();
                let bd = resolver_bin_dir.clone();
                let td = resolver_temp_dir.clone();
                let aq = match quality {
                    DownloadQuality::Best => AudioQuality::High,
                    DownloadQuality::High => AudioQuality::Normal,
                    DownloadQuality::Normal => AudioQuality::Low,
                };
                Box::pin(async move {
                    resolve_stream_multi_tier(
                        &c,
                        &sc,
                        &video_id,
                        StreamResolveOptions {
                            audio_quality: aq,
                            video_quality: VideoQuality::Auto,
                            want_video: false,
                            bin_dir: &bd,
                            temp_dir: &td,
                        },
                    )
                    .await
                })
            });

        let persistence: Arc<dyn ytmusic_core::DownloadPersistence> = Arc::new(storage.clone());
        let downloads = DownloadManager::with_client_and_bin_dir(
            dl_dir,
            config.downloads.quality,
            resolver_fn,
            Some(persistence),
            http.clone(),
            Some(paths.bin_dir()),
        );

        let audio = AudioEngine::new();
        let (integrations, integration_rx) = IntegrationHandle::spawn(config);

        let streams = Arc::new(LiveStreams {
            audio_rx: Mutex::new(Some(audio.subscribe())),
            downloads_rx: Mutex::new(Some(downloads.subscribe())),
            integrations_rx: Mutex::new(Some(integration_rx)),
        });
        let _ = LIVE_STREAMS.set(streams);

        let detected_browsers = ytmusic_auth::detect_available_browsers();

        Ok(Self {
            paths,
            storage,
            client,
            stream_cache,
            downloads,
            audio,
            integrations,
            http,
            detected_browsers,
        })
    }

    pub fn ytdlp_path(&self) -> Option<PathBuf> {
        find_ytdlp(&self.paths.bin_dir())
    }
}

pub fn route_cache_key(route: &Route) -> Option<String> {
    match route {
        Route::Home => Some("home".into()),
        Route::Explore => Some("explore".into()),
        Route::NewReleases => Some("new_releases".into()),
        Route::Charts => Some("charts".into()),
        Route::Moods => Some("moods".into()),
        Route::History => Some("history".into()),
        Route::Library { tab } => Some(format!("library:{}", tab.browse_id())),
        Route::Search { query, params } => Some(format!(
            "search:{}:{}",
            query.trim().to_lowercase(),
            params.as_deref().unwrap_or("")
        )),
        Route::Browse { target } => Some(format!(
            "browse:{}:{}",
            target.id,
            target.params.as_deref().unwrap_or("")
        )),
        Route::Listening | Route::Downloads { .. } | Route::Settings { .. } => None,
    }
}

/// Fetches a page for any catalog route, honoring strict offline mode, signed-out gates,
/// and SQLite LRU page cache fallback.
pub async fn fetch_page_for_route(
    client: InnertubeClient,
    storage: Storage,
    route: Route,
    force_refresh: bool,
) -> Result<Page, String> {
    // Signed-out gate: never fire unauthenticated fetches for user-private Library/History routes
    if matches!(route, Route::Library { .. } | Route::History) && !client.is_signed_in() {
        return Ok(Page {
            header: None,
            chips: Vec::new(),
            sections: Vec::new(),
            continuation: None,
        });
    }

    let cache_key = route_cache_key(&route);

    // Offline mode strictly serves cached pages or returns Offline without touching network
    if client.is_offline() {
        if let Some(key) = cache_key.as_deref()
            && let Ok(Some((page, _))) = storage.get_cached_page(key)
        {
            return Ok(page);
        }
        return Err(CoreError::Offline.to_string());
    }

    // Serve fresh cache quickly when not force-refreshing (for instant back/forward UX)
    let now_ms = chrono::Utc::now().timestamp_millis();
    if !force_refresh
        && let Some(key) = cache_key.as_deref()
        && let Ok(Some((page, saved_at))) = storage.get_cached_page(key)
        && now_ms.saturating_sub(saved_at) < 3 * 60 * 1000
    {
        return Ok(page);
    }

    let raw_res = match &route {
        Route::Home => client.browse("FEmusic_home", None, None).await,
        Route::Explore => client.browse("FEmusic_explore", None, None).await,
        Route::NewReleases => client.browse("FEmusic_new_releases", None, None).await,
        Route::Charts => client.browse("FEmusic_charts", None, None).await,
        Route::Moods => client.browse("FEmusic_moods_and_genres", None, None).await,
        Route::History => client.browse("FEmusic_history", None, None).await,
        Route::Library { tab } => client.browse(tab.browse_id(), None, None).await,
        Route::Search { query, params } => {
            if query.trim().is_empty() {
                return Ok(Page {
                    header: None,
                    chips: Vec::new(),
                    sections: Vec::new(),
                    continuation: None,
                });
            }
            client.search(query, params.as_deref(), None).await
        }
        Route::Browse { target } => {
            client
                .browse(&target.id, target.params.as_deref(), None)
                .await
        }
        Route::Listening | Route::Downloads { .. } | Route::Settings { .. } => {
            return Ok(Page {
                header: None,
                chips: Vec::new(),
                sections: Vec::new(),
                continuation: None,
            });
        }
    };

    match raw_res {
        Ok(raw) => {
            let page = if matches!(route, Route::Search { .. }) {
                parse_search_page(&raw)
            } else {
                parse_browse_page(&raw)
            };
            if let Some(key) = cache_key.as_deref() {
                let _ = storage.save_cached_page(key, &page, now_ms);
            }
            Ok(page)
        }
        Err(err) => {
            // Fall back to stale cache if network hiccups
            if let Some(key) = cache_key.as_deref()
                && let Ok(Some((page, _))) = storage.get_cached_page(key)
            {
                return Ok(page);
            }
            Err(err.to_string())
        }
    }
}

pub async fn fetch_continuation_page(
    client: InnertubeClient,
    route: Route,
    token: String,
) -> Result<Page, String> {
    if client.is_offline() {
        return Err(CoreError::Offline.to_string());
    }
    let raw = match route {
        Route::Search {
            ref query,
            ref params,
        } => client
            .search(query, params.as_deref(), Some(&token))
            .await
            .map_err(|e| e.to_string())?,
        _ => client
            .browse("", None, Some(&token))
            .await
            .map_err(|e| e.to_string())?,
    };
    Ok(parse_continuation(&raw))
}

pub async fn fetch_suggestions_list(
    client: InnertubeClient,
    query: String,
) -> Result<Vec<SearchSuggestion>, String> {
    if client.is_offline() || query.trim().len() < 2 {
        return Ok(Vec::new());
    }
    let raw = client
        .search_suggestions(&query)
        .await
        .map_err(|e| e.to_string())?;
    Ok(parse_suggestions(&raw))
}

pub async fn fetch_account(client: InnertubeClient) -> AccountInfo {
    if !client.is_signed_in() || client.is_offline() {
        return AccountInfo {
            signed_in: client.is_signed_in(),
            ..AccountInfo::default()
        };
    }
    match client.account_menu().await {
        Ok(raw) => parse_account_info(&raw),
        Err(err) => {
            tracing::warn!("account_menu failed: {err}");
            AccountInfo {
                signed_in: true,
                ..AccountInfo::default()
            }
        }
    }
}

pub async fn fetch_queue_for_watch(
    client: InnertubeClient,
    video_id: Option<String>,
    playlist_id: Option<String>,
    params: Option<String>,
) -> Option<ParsedQueue> {
    if client.is_offline() {
        return None;
    }
    match client
        .next(
            video_id.as_deref(),
            playlist_id.as_deref(),
            params.as_deref(),
            None,
        )
        .await
    {
        Ok(raw) => Some(parse_queue(&raw)),
        Err(err) => {
            tracing::warn!("watch next queue fetch failed: {err}");
            None
        }
    }
}

pub async fn fetch_playlist_options_for_video(
    client: InnertubeClient,
    video_id: String,
) -> Result<Vec<PlaylistOption>, String> {
    let raw = client
        .add_to_playlist_options(&video_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(parse_playlist_options(&raw))
}

/// Resolves playback audio source: local downloaded file first when preferred or offline,
/// otherwise multi-tier Innertube `/player` + `yt-dlp` fallback.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_playback_source(
    client: InnertubeClient,
    cache: StreamCache,
    downloads: DownloadManager,
    bin_dir: PathBuf,
    temp_dir: PathBuf,
    config: AppConfig,
    video_id: String,
    want_video: bool,
) -> Result<(AudioSource, Option<ResolvedStream>), String> {
    // Prefer local downloaded audio when offline OR prefer_downloaded (and video isn't explicitly requested)
    if (config.downloads.offline_mode || (config.downloads.prefer_downloaded && !want_video))
        && let Some(local_path) = downloads.resolve_local_file(&video_id)
    {
        return Ok((
            AudioSource::LocalFile {
                path: local_path,
                video_id,
            },
            None,
        ));
    }

    if config.downloads.offline_mode {
        return Err("This track is not downloaded for offline playback.".into());
    }

    let resolved = resolve_stream_multi_tier(
        &client,
        &cache,
        &video_id,
        StreamResolveOptions {
            audio_quality: config.quality.audio,
            video_quality: config.quality.video,
            want_video,
            bin_dir: &bin_dir,
            temp_dir: &temp_dir,
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    let source = AudioSource::RemoteUrl {
        url: resolved.audio_url.clone(),
        headers: resolved.headers.clone(),
        content_length: resolved.content_length,
        ext_hint: Some(resolved.ext.clone()),
        video_id,
    };
    Ok((source, Some(resolved)))
}

/// Complete timed + plain lyrics pipeline with video-to-song studio fallback,
/// `segmentMap` / SponsorBlock `music_offtopic` alignment (never caching transient errors!),
/// and SQLite persistence.
pub async fn fetch_lyrics_pipeline(
    client: InnertubeClient,
    storage: Storage,
    track: Track,
    lyrics_browse_id: Option<String>,
    counterpart_segments: HashMap<String, (String, Vec<Segment>)>,
) -> (Option<Lyrics>, f64) {
    let saved_offset = storage.get_lyrics_offset(&track.id).unwrap_or(0.0);

    // 1. SQLite cache hit (instant, works offline!)
    if let Ok(Some((cached, offset))) = storage.get_cached_lyrics(&track.id) {
        return (Some(cached), offset);
    }

    if client.is_offline() {
        return (None, saved_offset);
    }

    // 2. Direct lyrics browse ID (either supplied by watch-next or fetched via next())
    let browse_id = match lyrics_browse_id {
        Some(id) => Some(id),
        None => client
            .next(Some(&track.id), None, None, None)
            .await
            .ok()
            .and_then(|raw| parse_queue(&raw).lyrics_browse_id),
    };

    if let Some(bid) = browse_id.as_deref() {
        // Prefer ANDROID_MUSIC timed lyrics
        if let Ok(raw) = client.browse_android_music(bid).await
            && let Some(lyrics) = parse_timed_lyrics(&raw)
            && !lyrics.lines.is_empty()
        {
            let _ = storage.save_cached_lyrics(&track.id, &lyrics);
            return (Some(lyrics), saved_offset);
        }
        // Fallback to WEB_REMIX plain lyrics
        if let Ok(raw) = client.browse_anonymous(bid, None).await
            && let Some(lyrics) = parse_timed_lyrics(&raw)
        {
            let _ = storage.save_cached_lyrics(&track.id, &lyrics);
            return (Some(lyrics), saved_offset);
        }
    }

    // 3. Video-to-song studio lyrics borrowing when playing a Music Video
    if track.video_type == VideoType::MusicVideo || browse_id.is_none() {
        let (song_id_opt, known_segments) = match counterpart_segments.get(&track.id) {
            Some((cid, segs)) => (Some(cid.clone()), segs.clone()),
            None => {
                // Search for matching studio song candidate
                let query = song_search_query(&track.title, &track.author);
                let song_id = if !query.is_empty() {
                    client
                        .search(&query, Some("EgWKAQIIAWoMEAMQBBAJEAoQBRAV"), None)
                        .await
                        .ok()
                        .and_then(|raw| {
                            let page = parse_search_page(&raw);
                            let candidates: Vec<_> =
                                page.sections.into_iter().flat_map(|s| s.items).collect();
                            match_song_candidate(&track.title, &track.author, &candidates)
                        })
                } else {
                    None
                };
                (song_id, Vec::new())
            }
        };

        if let Some(song_id) = song_id_opt
            && song_id != track.id
            && let Ok(next_raw) = client.next(Some(&song_id), None, None, None).await
            && let Some(song_lyrics_bid) = parse_queue(&next_raw).lyrics_browse_id
            && let Ok(raw) = client.browse_android_music(&song_lyrics_bid).await
            && let Some(mut borrowed) = parse_timed_lyrics(&raw)
            && !borrowed.lines.is_empty()
        {
            borrowed.borrowed = true;
            let mut cacheable = true;

            if !known_segments.is_empty() {
                borrowed.lines = place_lines(&borrowed.lines, &known_segments);
                borrowed.unsure = false;
            } else {
                // Try SponsorBlock music_offtopic alignment
                match fetch_sponsorblock_skips(client.http_client(), &track.id).await {
                    SponsorBlockResult::Segments(skips) if !skips.is_empty() => {
                        let song_dur = borrowed
                            .lines
                            .last()
                            .map(|l| l.end_secs)
                            .unwrap_or(track.duration_seconds as f64);
                        let segs = parts_between(&skips, song_dur, track.duration_seconds as f64);
                        if !segs.is_empty() {
                            borrowed.lines = place_lines(&borrowed.lines, &segs);
                            borrowed.unsure = false;
                        } else {
                            borrowed.unsure = true;
                        }
                    }
                    SponsorBlockResult::NoneFound => {
                        borrowed.unsure = true;
                    }
                    SponsorBlockResult::Segments(_) => {
                        borrowed.unsure = true;
                    }
                    SponsorBlockResult::TransientError(_) => {
                        // CRITICAL: never permanently cache transient SponsorBlock errors!
                        borrowed.unsure = true;
                        cacheable = false;
                    }
                }
            }

            if cacheable {
                let _ = storage.save_cached_lyrics(&track.id, &borrowed);
            }
            return (Some(borrowed), saved_offset);
        }
    }

    (None, saved_offset)
}

pub async fn fetch_image_bytes(http: reqwest::Client, url: String) -> Option<Vec<u8>> {
    // Support local file paths directly (offline downloaded cover art!)
    let path = Path::new(&url);
    if path.is_absolute() && path.is_file() {
        return tokio::fs::read(path).await.ok();
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return None;
    }
    let resp = http.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.bytes().await.ok().map(|b| b.to_vec())
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::time::Instant;
    use ytmusic_audio::open_audio_source;
    use ytmusic_core::{AudioQuality, VideoQuality};

    /// Live network smoke test (`cargo test -p ytmusic-app -- --ignored --nocapture`)
    /// verifying fast Tier 1 (`VISIONOS`) stream resolution + full `open_audio_source` +
    /// Symphonia packet decoding across both normal songs and 24/7 live HLS stations.
    #[tokio::test]
    #[ignore]
    async fn live_stream_resolve_and_decode_benchmark() {
        let client = InnertubeClient::new(None, false).expect("innertube client");
        let cache = StreamCache::default();
        let bin_dir = std::env::temp_dir().join("ytmusic-live-test-bin");
        let temp_dir = std::env::temp_dir().join("ytmusic-live-test-tmp");
        let _ = std::fs::create_dir_all(&bin_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let tracks = [
            ("FXk4oLgkKL0", false),
            ("2f97EtHjB-s", false),
            ("Xrad79SqK7w", false),
            ("DPEodkHzH-s", false),
            ("c0Y4PqvDvqc", true),
            ("4J41KdZ3JR8", true),
        ];

        for (vid, expect_live) in tracks {
            let t0 = Instant::now();
            let resolved = resolve_stream_multi_tier(
                &client,
                &cache,
                vid,
                StreamResolveOptions {
                    audio_quality: AudioQuality::High,
                    video_quality: VideoQuality::Auto,
                    want_video: false,
                    bin_dir: &bin_dir,
                    temp_dir: &temp_dir,
                },
            )
            .await
            .unwrap_or_else(|e| panic!("failed to resolve {vid}: {e}"));
            let resolve_ms = t0.elapsed().as_millis();

            let src = AudioSource::RemoteUrl {
                url: resolved.audio_url.clone(),
                headers: resolved.headers.clone(),
                content_length: resolved.content_length,
                ext_hint: Some(resolved.ext.clone()),
                video_id: vid.to_string(),
            };

            let t1 = Instant::now();
            let mut opened = tokio::task::spawn_blocking(move || open_audio_source(&src))
                .await
                .expect("join")
                .unwrap_or_else(|e| panic!("failed to open {vid}: {e}"));
            let open_ms = t1.elapsed().as_millis();

            // Decode 25 real packets to prove audio frames stream cleanly with zero errors.
            let t2 = Instant::now();
            let mut decoded_packets = 0usize;
            while decoded_packets < 25 {
                let pkt = opened
                    .format
                    .next_packet()
                    .unwrap_or_else(|e| panic!("demux error on {vid}: {e}"))
                    .unwrap_or_else(|| panic!("unexpected EOF on {vid}"));
                if pkt.track_id != opened.track_id {
                    continue;
                }
                let _audio = opened
                    .decoder
                    .decode(&pkt)
                    .unwrap_or_else(|e| panic!("decode error on {vid}: {e}"));
                decoded_packets += 1;
            }
            let decode_ms = t2.elapsed().as_millis();
            let total_ms = t0.elapsed().as_millis();

            eprintln!(
                "LIVE_BENCH {vid}: resolve={resolve_ms}ms open={open_ms}ms decode25={decode_ms}ms total={total_ms}ms | ext={} codec={} live={} dur={:.1}s sr={}",
                resolved.ext,
                opened.codec_name,
                opened.is_live || resolved.is_live,
                opened.duration_secs,
                opened.sample_rate,
            );

            assert_eq!(
                opened.is_live || resolved.is_live,
                expect_live,
                "unexpected is_live for {vid}"
            );
            if expect_live {
                assert_eq!(opened.duration_secs, 0.0, "live duration must stay 0.0");
            } else {
                assert!(opened.duration_secs > 30.0, "VOD track must have duration");
            }
            assert!(
                total_ms < 2_500,
                "track {vid} took {total_ms}ms (>2.5s budget!)"
            );
        }
    }
}

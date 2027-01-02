use crate::output::Output;
use crate::plays::PlayReports;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError};
use std::time::Duration;
use tokio::sync::{Mutex, OnceCell, Semaphore, mpsc, watch};
use ytmusic_audio::{AudioEvent, AudioSource};
use ytmusic_auth::{AuthCookies, DetectedBrowser};
use ytmusic_core::{
    Account, AccountInfo, AppConfig, AppPaths, AudioQuality, CoreError, DownloadManager,
    DownloadQuality, DownloadSnapshot, Identity, InnertubeClient, LibraryTab, Lyrics, Mark, Page,
    ParsedQueue, PlaylistOption, ResolvedStream, Route, SearchSuggestion, Segment, Storage,
    StreamCache, StreamResolveOptions, Track, VideoType, fetch_marks, find_ytdlp,
    match_song_candidate_with_duration, parse_account_info, parse_accounts, parse_browse_page,
    parse_continuation, parse_playlist_options, parse_queue, parse_search_page, parse_suggestions,
    parse_timed_lyrics, place_lines, resolve_stream_multi_tier, resolve_video_alignment,
    song_search_query,
};
use ytmusic_integrations::{IntegrationEvent, IntegrationHandle};
use ytmusic_ui::glow::Made;
use ytmusic_ui::image_cache::Light;

/// Process-wide channel registry enabling `iced::Subscription::run_with` (which requires
/// `Hash + 'static` keys + function pointers) to stream events from live background engines.
pub struct LiveStreams {
    pub audio_rx: Mutex<Option<tokio::sync::broadcast::Receiver<AudioEvent>>>,
    pub downloads_rx: Mutex<Option<watch::Receiver<DownloadSnapshot>>>,
    pub integrations_rx: Mutex<Option<mpsc::UnboundedReceiver<IntegrationEvent>>>,
}

static LIVE_STREAMS: OnceLock<Arc<LiveStreams>> = OnceLock::new();

/// The stretch of a track in which its position changes nothing on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quiet {
    pub generation: u64,
    pub from: f64,
    pub until: f64,
}

static QUIET: std::sync::Mutex<Option<Quiet>> = std::sync::Mutex::new(None);

/// The player reports its position 15 times a second, and every message builds the window anew.
pub fn keep_quiet(quiet: Quiet) {
    *QUIET.lock().unwrap_or_else(PoisonError::into_inner) = Some(quiet);
}

/// Whether the app has to hear of `event`.
pub fn matters(event: &AudioEvent) -> bool {
    let quiet = *QUIET.lock().unwrap_or_else(PoisonError::into_inner);
    match (event, quiet) {
        (
            AudioEvent::Progress {
                generation,
                position_secs,
                ..
            },
            Some(quiet),
        ) => *generation != quiet.generation || !(quiet.from..quiet.until).contains(position_secs),
        _ => true,
    }
}

pub fn live_streams() -> Option<Arc<LiveStreams>> {
    LIVE_STREAMS.get().cloned()
}

/// Runtime backend services owned by `YtMusicApp`.
pub struct Services {
    pub paths: AppPaths,
    pub storage: Storage,
    pub client: InnertubeClient,
    pub plays: PlayReports,
    pub stream_cache: StreamCache,
    pub downloads: DownloadManager,
    pub audio: Output,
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
        client.set_identity(config.identity.clone());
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
                            bin_dir: &bd,
                            temp_dir: &td,
                        },
                    )
                    .await
                })
            });

        // A download may take as long as it likes while something still arrives
        let loader = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("failed to initialize HTTP client: {e}"))?;
        let persistence: Arc<dyn ytmusic_core::DownloadPersistence> = Arc::new(storage.clone());
        let downloads = DownloadManager::with_client_and_bin_dir(
            dl_dir,
            config.downloads.quality,
            resolver_fn,
            Some(persistence),
            loader,
            Some(paths.bin_dir()),
        );

        let plays = PlayReports::new(client.clone());
        let audio = Output::new();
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
            plays,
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

    let session = client.session();
    let is_same = || client.session() == session;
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
            if let Some(key) = cache_key.as_deref().filter(|_| is_same()) {
                let _ = storage.save_cached_page(key, &page, now_ms);
            }
            // The account may have been switched just before it was saved
            if !is_same() {
                let _ = storage.clear_page_cache();
                return Err("The account was switched".to_owned());
            }
            Ok(page)
        }
        Err(err) => {
            // Fall back to stale cache if network hiccups
            if let Some(key) = cache_key.as_deref().filter(|_| is_same())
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

/// All of a tab of the library, which comes in parts.
pub async fn fetch_library(
    client: InnertubeClient,
    storage: Storage,
    tab: LibraryTab,
    anew: bool,
) -> Result<Page, String> {
    const MOST_PARTS: usize = 30;
    let route = Route::Library { tab };
    let mut page = fetch_page_for_route(client.clone(), storage, route.clone(), anew).await?;
    for _ in 0..MOST_PARTS {
        let Some((section, token)) = page.more() else {
            break;
        };
        match fetch_continuation_page(client.clone(), route.clone(), token).await {
            Ok(more) => page.add(section, more),
            Err(error) => {
                tracing::warn!("Only a part of the library could be loaded: {error}");
                break;
            }
        }
    }
    Ok(page)
}

/// Loads the rest of an album or a playlist. When that fails on the way, what there is so far comes with the
/// error.
pub async fn fetch_whole_list(client: InnertubeClient, mut page: Page) -> (Page, Option<String>) {
    /// A hundred songs each, and playlists end at 5000.
    const MOST_PAGES: usize = 50;
    for _ in 0..MOST_PAGES {
        let Some((section, token)) = page.more_tracks() else {
            break;
        };
        match fetch_continuation_page(client.clone(), Route::Home, token).await {
            Ok(more) => page.add(section, more),
            Err(error) => return (page, Some(error)),
        }
    }
    (page, None)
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
        // This account is none of the session's
        Err(CoreError::Api {
            status: 401 | 403, ..
        }) if client.identity() != Identity::default() => AccountInfo::default(),
        Err(err) => {
            tracing::warn!("account_menu failed: {err}");
            AccountInfo {
                signed_in: true,
                ..AccountInfo::default()
            }
        }
    }
}

/// Which accounts there are to switch between.
pub async fn fetch_accounts(client: InnertubeClient) -> Vec<Account> {
    match client.accounts().await {
        Ok(raw) => parse_accounts(&raw),
        Err(why) => {
            tracing::warn!("the accounts are unknown: {why}");
            Vec::new()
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
    let clean_pid = playlist_id
        .as_deref()
        .map(ytmusic_core::normalize_playlist_id)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let next_res = client
        .next(
            video_id.as_deref(),
            clean_pid.as_deref(),
            params.as_deref(),
            None,
        )
        .await;

    match next_res {
        Ok(raw) => {
            let mut parsed = parse_queue(&raw);
            if parsed.playlist_id.is_none() {
                parsed.playlist_id = clean_pid.clone();
            }
            if !parsed.items.is_empty() || video_id.is_some() {
                return Some(parsed);
            }
        }
        Err(err) => {
            tracing::warn!("watch next queue fetch failed: {err}");
            if video_id.is_some() {
                return None;
            }
        }
    }

    // Fallback for playlist-only watch endpoints (e.g. Recaps / Library playlists) when `/next`
    // returns empty without an explicit opening `videoId`: browse the collection and start from its tracks.
    let pid = clean_pid?;
    let browse_id = if pid.starts_with("VL")
        || pid.starts_with("MPRE")
        || pid.starts_with("OLAK")
        || pid.starts_with("FEmusic_")
    {
        pid.clone()
    } else {
        format!("VL{pid}")
    };

    let raw = client.browse(&browse_id, None, None).await.ok()?;
    let page = parse_browse_page(&raw);
    let mut items: Vec<ytmusic_core::QueueItem> = page
        .sections
        .iter()
        .flat_map(|s| s.items.iter())
        .filter_map(ytmusic_core::QueueManager::queue_item_from_item)
        .collect();
    for qi in &mut items {
        if qi.track.playlist_id.is_none() {
            qi.track.playlist_id = Some(pid.clone());
        }
    }
    if items.is_empty() {
        return None;
    }

    Some(ParsedQueue {
        items,
        current_index: Some(0),
        playlist_id: Some(pid),
        ..ParsedQueue::default()
    })
}

/// What comes after a list that is handed out in parts, or a radio of its last song when there is no more of it.
pub async fn fetch_more_songs(
    client: InnertubeClient,
    token: Option<String>,
    seed: String,
) -> (Vec<ytmusic_core::QueueItem>, Option<String>) {
    let radio = format!("RDAMVM{seed}");
    let answer = match token.as_deref() {
        Some(token) => client.next(None, None, None, Some(token)).await,
        None => client.next(Some(&seed), Some(&radio), None, None).await,
    };
    match answer {
        Ok(raw) => {
            let parsed = parse_queue(&raw);
            (parsed.items, parsed.continuation)
        }
        Err(error) => {
            tracing::warn!("No more songs for the queue: {error}");
            (Vec::new(), None)
        }
    }
}

/// Every song of an album or a playlist, given its page or the id of that.
pub async fn fetch_list_for_queue(
    client: InnertubeClient,
    storage: Storage,
    known: Option<Page>,
    route: Route,
) -> Result<Vec<ytmusic_core::QueueItem>, String> {
    let page = match known {
        Some(page) => page,
        None => fetch_page_for_route(client.clone(), storage, route, false).await?,
    };
    let (page, _) = fetch_whole_list(client, page).await;
    let songs = page.tracks().iter();
    Ok(songs
        .filter_map(ytmusic_core::QueueManager::queue_item_from_item)
        .collect())
}

/// Opens the folder of a file with the file marked, or at least the folder.
pub async fn reveal(file: PathBuf) {
    let marked = tokio::process::Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!(
            "array:string:{}",
            // Commas would part it
            url::Url::from_file_path(&file)
                .map_or_else(|()| String::new(), |url| url.as_str().replace(',', "%2C"))
        ))
        .arg("string:")
        .output()
        .await;
    if !marked.is_ok_and(|answer| answer.status.success())
        && let Some(folder) = file.parent()
    {
        let _ = open::that(folder);
    }
}

/// Waits up to ten minutes if there is no connection. Returns whether there is one.
pub async fn wait_for_youtube(client: &InnertubeClient) -> bool {
    for _ in 0..150 {
        if can_reach_youtube(client).await {
            return true;
        }
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    false
}

pub async fn can_reach_youtube(client: &InnertubeClient) -> bool {
    let ask = client
        .http_client()
        .get("https://music.youtube.com/generate_204")
        .timeout(Duration::from_secs(8));
    ask.send().await.is_ok()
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

/// What it takes to find out where a song can be streamed from.
#[derive(Clone)]
pub struct StreamFinder {
    pub client: InnertubeClient,
    pub cache: StreamCache,
    pub downloads: DownloadManager,
    pub bin_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub config: AppConfig,
}

impl StreamFinder {
    /// Where to play a song from: a downloaded one from its file, where that is wanted.
    pub async fn sound(
        &self,
        video_id: String,
    ) -> Result<(AudioSource, Option<ResolvedStream>), String> {
        let downloads = &self.config.downloads;
        if (downloads.offline_mode || downloads.prefer_downloaded)
            && let Some(path) = self.downloads.resolve_local_file(&video_id)
        {
            return Ok((AudioSource::LocalFile { path, video_id }, None));
        }
        if downloads.offline_mode {
            return Err("This track is not downloaded for offline playback.".into());
        }

        let resolved = self.stream(&video_id).await?;
        let source = AudioSource::RemoteUrl {
            url: resolved.audio_url.clone(),
            headers: resolved.headers.clone(),
            content_length: resolved.content_length,
            ext_hint: Some(resolved.ext.clone()),
            video_id,
        };
        Ok((source, Some(resolved)))
    }

    /// The addresses of its sound and its video.
    pub async fn stream(&self, video_id: &str) -> Result<ResolvedStream, String> {
        let options = StreamResolveOptions {
            audio_quality: self.config.quality.audio,
            bin_dir: &self.bin_dir,
            temp_dir: &self.temp_dir,
        };
        resolve_stream_multi_tier(&self.client, &self.cache, video_id, options)
            .await
            .map_err(|error| error.to_string())
    }

    /// The same, for a video whose address is no longer good.
    pub async fn stream_again(&self, video_id: &str) -> Result<ResolvedStream, String> {
        self.cache.invalidate(video_id).await;
        self.stream(video_id).await
    }
}

/// How long saved lyrics without times are shown before YouTube is asked again for timed ones.
const PLAIN_LYRICS_LAST_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Complete timed + plain lyrics pipeline with music-video studio borrowing,
/// YouTube `segmentMap` + SponsorBlock `music_offtopic` + exact-length alignment
/// (never caching transient errors!), and SQLite persistence.
pub async fn fetch_lyrics_pipeline(
    client: InnertubeClient,
    storage: Storage,
    track: Track,
    lyrics_browse_id: Option<String>,
    counterpart_segments: HashMap<String, (String, Vec<Segment>)>,
) -> (Option<Lyrics>, f64) {
    const SONGS_SEARCH_PARAMS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";

    let saved_offset = storage.get_lyrics_offset(&track.id).unwrap_or(0.0);
    let has_new_counterpart = counterpart_segments.contains_key(&track.id);

    // 1. SQLite cache hit (instant, works offline!)
    // Upgrade stale plain-only cache hits, or `unsure` cache hits once YouTube's official
    // counterpart segmentMap becomes available.
    let mut saved = None;
    if let Ok(Some((cached, offset, saved_at))) = storage.get_cached_lyrics(&track.id) {
        let age = chrono::Utc::now().timestamp_millis() - saved_at;
        let should_upgrade = !client.is_offline()
            && !track.is_live
            && track.video_type != VideoType::PodcastEpisode
            && ((cached.lines.is_empty() && age >= PLAIN_LYRICS_LAST_MS)
                || (cached.unsure && has_new_counterpart));
        if !should_upgrade {
            return (Some(cached), offset);
        }
        saved = Some(cached);
    }

    if client.is_offline() || track.is_live || track.video_type == VideoType::PodcastEpisode {
        return (None, saved_offset);
    }

    // 2. Fetch watch-next metadata (lyrics browseId, counterpart segmentMap, real title/author/duration)
    //    AND SponsorBlock `music_offtopic` skips in parallel so alignment adds zero extra wait.
    let need_watch = lyrics_browse_id.is_none()
        || !has_new_counterpart
        || track.duration_seconds == 0
        || track.author.trim().is_empty()
        || track.title == crate::app::UNNAMED;

    // Plain text is not kept after a failed request, which may have had timed lyrics.
    let mut failed = false;
    let mut answer = |result: Result<_, CoreError>| {
        failed |= result.is_err();
        result.ok()
    };

    let watch_fut = async {
        if need_watch {
            answer(client.next(Some(&track.id), None, None, None).await)
                .map(|raw| parse_queue(&raw))
        } else {
            None
        }
    };
    let marks_fut = find_marks(client.http_client().clone(), track.id.clone());

    let (parsed_watch, marks) = tokio::join!(watch_fut, marks_fut);

    let browse_id = lyrics_browse_id.or_else(|| {
        parsed_watch
            .as_ref()
            .and_then(|p| p.lyrics_browse_id.clone())
    });

    let watch_track = parsed_watch
        .as_ref()
        .and_then(|p| p.items.iter().find(|q| q.track.id == track.id))
        .map(|q| &q.track);

    let video_title = if track.title.trim().is_empty() || track.title == crate::app::UNNAMED {
        watch_track
            .map(|t| t.title.clone())
            .unwrap_or_else(|| track.title.clone())
    } else {
        track.title.clone()
    };
    let video_author = if track.author.trim().is_empty() {
        watch_track
            .map(|t| t.author.clone())
            .unwrap_or_else(|| track.author.clone())
    } else {
        track.author.clone()
    };
    let video_dur_secs: u32 = if track.duration_seconds > 0 {
        track.duration_seconds
    } else {
        watch_track.map(|t| t.duration_seconds).unwrap_or(0)
    };

    // 3. Try native ANDROID_MUSIC synced timed lyrics FIRST.
    if let Some(bid) = browse_id.as_deref()
        && let Some(raw) = answer(client.browse_android_music(bid).await)
        && let Some(lyrics) = parse_timed_lyrics(&raw)
        && !lyrics.lines.is_empty()
    {
        let _ = storage.save_cached_lyrics(&track.id, &lyrics);
        return (Some(lyrics), saved_offset);
    }

    // 4. Studio-song synced lyrics borrowing for music videos & tracks without native timings
    //    (runs BEFORE plain-lyrics fallback so music videos with plain YouTube lyrics still get
    //    synced karaoke lyrics aligned via YouTube segmentMap, SponsorBlock, or exact length!).
    let counterpart = counterpart_segments.get(&track.id).or_else(|| {
        parsed_watch
            .as_ref()
            .and_then(|p| p.counterpart_segments.get(&track.id))
    });
    let (song_id_opt, yt_segments) = match counterpart {
        Some((cid, segs)) => (Some(cid.clone()), segs.clone()),
        None => {
            let query = song_search_query(&video_title, &video_author);
            let song_id = if !query.is_empty() {
                let found = client.search(&query, Some(SONGS_SEARCH_PARAMS), None).await;
                answer(found).and_then(|raw| {
                    let page = parse_search_page(&raw);
                    let candidates: Vec<_> =
                        page.sections.into_iter().flat_map(|s| s.items).collect();
                    match_song_candidate_with_duration(
                        &video_title,
                        &video_author,
                        &candidates,
                        (video_dur_secs > 0).then_some(video_dur_secs),
                    )
                })
            } else {
                None
            };
            (song_id, Vec::new())
        }
    };

    if let Some(song_id) = song_id_opt
        && song_id != track.id
        && let Some(next_raw) = answer(client.next(Some(&song_id), None, None, None).await)
    {
        let parsed_song = parse_queue(&next_raw);
        let song_dur_secs = parsed_song
            .items
            .iter()
            .find(|q| q.track.id == song_id)
            .map(|q| q.track.duration_seconds)
            .unwrap_or(0);

        if let Some(song_lyrics_bid) = parsed_song.lyrics_browse_id
            && let Some(raw) = answer(client.browse_android_music(&song_lyrics_bid).await)
            && let Some(mut borrowed) = parse_timed_lyrics(&raw)
            && !borrowed.lines.is_empty()
        {
            borrowed.borrowed = true;
            let skips: Vec<(f64, f64)> = marks
                .iter()
                .flatten()
                .map(|mark| (mark.start_secs, mark.end_secs))
                .collect();

            let song_len = if song_dur_secs > 0 {
                f64::from(song_dur_secs)
            } else {
                borrowed.lines.last().map_or(0.0, |l| l.end_secs)
            };
            let video_len = f64::from(video_dur_secs);

            if let Some(alignment) =
                resolve_video_alignment(&yt_segments, &skips, song_len, video_len)
            {
                if !alignment.segments.is_empty() {
                    borrowed.lines = place_lines(&borrowed.lines, &alignment.segments);
                }
                borrowed.unsure = false;
                if alignment.aligned_by_sponsorblock {
                    let note = "Lined up with the video by SponsorBlock";
                    borrowed.source = Some(match borrowed.source.take() {
                        Some(existing) if !existing.trim().is_empty() => {
                            format!("{}. {note}", existing.trim().trim_end_matches('.'))
                        }
                        _ => note.to_string(),
                    });
                }
            } else {
                borrowed.unsure = true;
            }

            // CRITICAL: never permanently cache transient SponsorBlock errors!
            if marks.is_ok() {
                let _ = storage.save_cached_lyrics(&track.id, &borrowed);
            }
            return (Some(borrowed), saved_offset);
        }
    }

    // 5. Fallback to WEB_REMIX plain lyrics only when no synced or borrowed lyrics exist.
    if let Some(bid) = browse_id.as_deref()
        && let Ok(raw) = client.browse_anonymous(bid, None).await
        && let Some(mut lyrics) = parse_timed_lyrics(&raw)
    {
        // The queue may still name the studio song, whose lyrics could have times.
        lyrics.unsure = failed || counterpart.is_none();
        if !failed {
            let _ = storage.save_cached_lyrics(&track.id, &lyrics);
        }
        return (Some(lyrics), saved_offset);
    }

    (saved, saved_offset)
}

/// What was asked for last, so that it is only asked for once.
type Lately<T> = std::sync::Mutex<VecDeque<(String, Arc<OnceCell<T>>)>>;

/// The place for `key` in `lately`, which keeps the last `most` of them.
fn lately<T>(lately: &Lately<T>, key: &str, most: usize) -> Arc<OnceCell<T>> {
    let mut lately = lately.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, cell)) = lately.iter().find(|(known, _)| known == key) {
        return cell.clone();
    }
    let cell = Arc::new(OnceCell::new());
    lately.push_back((key.to_owned(), cell.clone()));
    if lately.len() > most {
        lately.pop_front();
    }
    cell
}

static MARKS: Lately<Vec<Mark>> = Lately::new(VecDeque::new());
const MARKS_KEPT: usize = 64;
/// Lyrics wait for them.
const MARKS_TIMEOUT: Duration = Duration::from_secs(4);

/// The marks of a video, if they have been found already.
pub fn known_marks(video_id: &str) -> Option<Vec<Mark>> {
    lately(&MARKS, video_id, MARKS_KEPT).get().cloned()
}

/// What SponsorBlock says is not music in a video.
pub async fn find_marks(http: reqwest::Client, video_id: String) -> Result<Vec<Mark>, String> {
    let cell = lately(&MARKS, &video_id, MARKS_KEPT);
    let marks = cell.get_or_try_init(|| fetch_marks(&http, &video_id));
    // Whoever waits for somebody else's request asks again if that fails
    match tokio::time::timeout(MARKS_TIMEOUT, marks).await {
        Ok(marks) => marks.cloned(),
        Err(_) => Err("no answer in time".to_owned()),
    }
}

/// Why there is no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPicture {
    /// Asking again could help.
    NotNow,
    Gone,
}

/// Google turns requests away for a moment when many pictures load at once.
const PICTURE_RETRIES: [Duration; 3] = [
    Duration::from_millis(1200),
    Duration::from_millis(4000),
    Duration::from_millis(12000),
];
static PICTURES_AT_ONCE: Semaphore = Semaphore::const_new(12);

/// The sleeves that something was made from last, as most of them are used twice.
static SLEEVES: Lately<Vec<u8>> = Lately::new(VecDeque::new());
const SLEEVES_KEPT: usize = 16;

/// A picture, or one that is made from a sleeve.
pub async fn fetch_picture(http: reqwest::Client, url: String) -> Result<Vec<u8>, NoPicture> {
    let Some((made, sleeve)) = Made::split(&url) else {
        return fetch_image_bytes(http, url).await;
    };
    let cell = lately(&SLEEVES, sleeve, SLEEVES_KEPT);
    cell.get_or_try_init(|| fetch_image_bytes(http, sleeve.to_owned()))
        .await?;
    tokio::task::spawn_blocking(move || made.paint(cell.get()?))
        .await
        .ok()
        .flatten()
        .ok_or(NoPicture::Gone)
}

/// What a sleeve gives off, from its picture if that is there already.
pub async fn fetch_light(
    http: reqwest::Client,
    url: String,
    known: Option<Vec<u8>>,
) -> Option<Arc<Light>> {
    let picture = match known {
        Some(picture) => picture,
        None => fetch_image_bytes(http, url).await.ok()?,
    };
    let light = tokio::task::spawn_blocking(move || Light::of(&picture)).await;
    light.ok().flatten().map(Arc::new)
}

async fn fetch_image_bytes(http: reqwest::Client, url: String) -> Result<Vec<u8>, NoPicture> {
    // Support local file paths directly (offline downloaded cover art!)
    let path = Path::new(&url);
    if path.is_absolute() && path.is_file() {
        return tokio::fs::read(path).await.map_err(|_| NoPicture::NotNow);
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(NoPicture::Gone);
    }
    let mut found = request_picture(&http, &url).await;
    for pause in PICTURE_RETRIES {
        if found != Err(NoPicture::NotNow) {
            break;
        }
        // Not all of them at the same moment again
        tokio::time::sleep(pause.mul_f32(rand::random_range(0.7..1.3))).await;
        found = request_picture(&http, &url).await;
    }
    if let Err(reason) = found {
        tracing::warn!("no picture ({reason:?}): {url}");
    }
    found
}

async fn request_picture(http: &reqwest::Client, url: &str) -> Result<Vec<u8>, NoPicture> {
    let _turn = PICTURES_AT_ONCE.acquire().await;
    let not_now = |_| NoPicture::NotNow;
    let resp = http.get(url).send().await.map_err(not_now)?;
    match resp.status() {
        status if status.is_success() => {}
        status if status.is_client_error() && !matches!(status.as_u16(), 403 | 408 | 429) => {
            return Err(NoPicture::Gone);
        }
        _ => return Err(NoPicture::NotNow),
    }
    let bytes = resp.bytes().await.map_err(not_now)?;
    // A page that says something else is not a picture
    match image::guess_format(&bytes) {
        Ok(_) => Ok(bytes.to_vec()),
        Err(_) => Err(NoPicture::NotNow),
    }
}

#[cfg(test)]
mod quiet_tests {
    use super::*;

    #[test]
    fn only_a_position_that_changes_something_is_passed_on() {
        let at = |generation, position_secs| AudioEvent::Progress {
            generation,
            seeks: 0,
            position_secs,
            duration_secs: 200.0,
            is_live: false,
        };
        keep_quiet(Quiet {
            generation: 7,
            from: 10.0,
            until: 10.25,
        });
        assert!(!matters(&at(7, 10.07)));
        assert!(matters(&at(7, 10.25)));
        // Someone went back, or it is another song
        assert!(matters(&at(7, 3.0)));
        assert!(matters(&at(8, 10.07)));
        assert!(matters(&AudioEvent::TrackEnded {
            generation: 7,
            video_id: "a".into(),
        }));
    }
}

#[cfg(test)]
mod lyrics_tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn saved_plain_lyrics_are_there_at_once() {
        let client = InnertubeClient::new(None, false).unwrap();
        let storage = Storage::open_in_memory().unwrap();
        let words = Lyrics {
            lines: Vec::new(),
            plain: Some("Only the words".into()),
            source: None,
            borrowed: false,
            unsure: false,
        };
        storage.save_cached_lyrics("a", &words).unwrap();
        let track = Track {
            id: "a".into(),
            title: "Song".into(),
            author: "Artist".into(),
            artists: Vec::new(),
            album: None,
            channel_id: None,
            duration_seconds: 200,
            thumbnails: Vec::new(),
            like_status: ytmusic_core::LikeStatus::Unknown,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        };
        // Known when the lyrics were looked for, or they would be unsure
        let counterpart = HashMap::from([("a".into(), ("b".into(), Vec::new()))]);
        // Any request would have it wait
        let found = fetch_lyrics_pipeline(client, storage, track, None, counterpart).now_or_never();
        assert_eq!(found, Some((Some(words), 0.0)));
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Gives the answers one after the other and counts the requests.
    async fn server(answers: Vec<(&'static str, Vec<u8>)>) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/cover", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        tokio::spawn(async move {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = stream.read(&mut [0_u8; 4096]).await;
                let head = format!(
                    "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
            }
        });
        (url, count)
    }

    #[tokio::test]
    async fn refused_picture_is_asked_for_again() {
        let png = b"\x89PNG\r\n\x1a\n and the rest".to_vec();
        let answers = vec![
            ("429 Too Many Requests", Vec::new()),
            ("200 OK", png.clone()),
        ];
        let (url, count) = server(answers).await;
        let found = fetch_image_bytes(reqwest::Client::new(), url).await;
        assert_eq!(found, Ok(png));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn picture_that_is_gone_is_not() {
        let (url, count) = server(vec![("404 Not Found", Vec::new())]).await;
        let found = fetch_image_bytes(reqwest::Client::new(), url).await;
        assert_eq!(found, Err(NoPicture::Gone));
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn words_are_not_a_picture() {
        let (url, _) = server(vec![("200 OK", b"<html>sorry</html>".to_vec())]).await;
        let found = request_picture(&reqwest::Client::new(), &url).await;
        assert_eq!(found, Err(NoPicture::NotNow));
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::time::Instant;
    use ytmusic_audio::open_audio_source;
    use ytmusic_core::AudioQuality;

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

    /// Finds the videos in `VIDEOS`, a list of ids with commas between them, and tells which ones have no
    /// picture (`VIDEOS=... cargo test -p ytmusic-app live_videos -- --ignored --nocapture`).
    #[tokio::test]
    #[ignore]
    async fn live_videos_have_a_picture() {
        use futures_util::StreamExt;
        let client = InnertubeClient::new(None, false).expect("a client");
        let cache = StreamCache::default();
        let dir = std::env::temp_dir().join("ytmusic-live-test-bin");
        let _ = std::fs::create_dir_all(&dir);
        let videos = std::env::var("VIDEOS").unwrap_or_else(|_| "W3q8Od5qJio".to_owned());

        let found = futures_util::stream::iter(videos.split(',').map(|id| {
            let (client, cache, dir) = (&client, &cache, &dir);
            async move {
                let started = Instant::now();
                let options = StreamResolveOptions {
                    audio_quality: AudioQuality::High,
                    bin_dir: dir,
                    temp_dir: dir,
                };
                let stream = match resolve_stream_multi_tier(client, cache, id, options).await {
                    Ok(stream) => stream,
                    Err(error) => return Err(format!("{id}: {error}")),
                };
                let Some(size) = stream.video_sizes.first() else {
                    return Err(format!("{id}: no sizes"));
                };
                let mut request = client
                    .http_client()
                    .get(&size.url)
                    .header("Range", "bytes=0-99");
                for (name, value) in &stream.headers {
                    request = request.header(name, value);
                }
                match request.send().await {
                    Ok(answer) if answer.status().is_success() => {
                        Ok((size.label.clone(), started.elapsed().as_millis()))
                    }
                    Ok(answer) => Err(format!("{id} {}: {}", size.label, answer.status())),
                    Err(error) => Err(format!("{id}: {error}")),
                }
            }
        }))
        .buffer_unordered(4)
        .collect::<Vec<_>>()
        .await;

        let mut times: Vec<_> = found.iter().flatten().map(|(_, time)| *time).collect();
        times.sort_unstable();
        let missing: Vec<_> = found.iter().filter_map(|one| one.as_ref().err()).collect();
        println!(
            "{} of {} have a picture, half within {:?} ms, the slowest {:?} ms; without: {missing:#?}",
            times.len(),
            found.len(),
            times.get(times.len() / 2),
            times.last()
        );
    }

    /// Live network smoke test verifying music-video synced lyrics borrowing & alignment on
    /// real YouTube Music official videos (`Housewife` MV exact-length match + `Blinding Lights` MV
    /// + `Blank Space` MV SponsorBlock alignment).
    #[tokio::test]
    #[ignore]
    async fn live_music_video_borrowed_lyrics_pipeline() {
        let client = InnertubeClient::new(None, false).expect("innertube client");
        let storage = Storage::open_in_memory().expect("in-memory storage");

        let cases = [
            ("DPEodkHzH-s", "Housewife", "Tate McRae", 210),
            (
                "4NRXx6U8ABQ",
                "Blinding Lights (Official Video)",
                "The Weeknd",
                263,
            ),
            ("e-ORhEE9VVg", "Blank Space", "Taylor Swift", 273),
        ];

        for (vid, title, author, dur) in cases {
            let track = Track {
                id: vid.to_string(),
                title: title.to_string(),
                author: author.to_string(),
                artists: Vec::new(),
                album: None,
                channel_id: None,
                duration_seconds: dur,
                thumbnails: Vec::new(),
                like_status: ytmusic_core::LikeStatus::Unknown,
                video_type: VideoType::MusicVideo,
                is_live: false,
                local_path: None,
                local_cover_path: None,
                playlist_id: None,
            };

            let t0 = Instant::now();
            let (lyrics_opt, _offset) =
                fetch_lyrics_pipeline(client.clone(), storage.clone(), track, None, HashMap::new())
                    .await;
            let elapsed_ms = t0.elapsed().as_millis();
            let lyrics = lyrics_opt.unwrap_or_else(|| panic!("expected lyrics for MV {vid}"));
            let first_start = lyrics.lines.first().map(|l| l.start_secs).unwrap_or(-1.0);
            eprintln!(
                "MV_LYRICS {vid} ({title}): {elapsed_ms}ms | lines={} borrowed={} unsure={} first_start={first_start:.2}s source={:?}",
                lyrics.lines.len(),
                lyrics.borrowed,
                lyrics.unsure,
                lyrics.source,
            );
            assert!(
                !lyrics.lines.is_empty(),
                "MV {vid} must get synced lines from studio recording"
            );
            assert!(lyrics.borrowed, "MV {vid} lyrics should be marked borrowed");
        }
    }
}

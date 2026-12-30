use crate::message::AppMessage;
use crate::services::{self, Services};
use crate::subscriptions;
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{self, image as iced_image};
use iced::{Element, Size, Subscription, Task, Theme, clipboard, system, theme, window};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use ytmusic_audio::{AudioCommand, AudioEvent, AudioSource, LoopBounds, SpectrumFrame};
use ytmusic_auth::AuthCookies;
use ytmusic_core::{
    AbLoop, AccountInfo, AppPaths, AppearanceScheme, BarPoint, BrowseTarget, Chip,
    DownloadCollectionRequest, DownloadJob, DownloadJobStatus, DownloadTrackRequest,
    DownloadedCollection, DownloadedTrack, Endpoint, EngineStatus, EqPreset, Item, ItemKind,
    LEVEL_BANDS, LikeStatus, Link, ListeningSummary, LyricLine, Lyrics, Page, PanelTab,
    ParsedQueue, PinnedItem, PlayRecord, PlaybackState, PrevAction, QueueItem, QueueManager,
    RankedItem, RepeatMode, Route, Section, SectionLayout, Segment, SettingsTab, Settler,
    SidebarLibraryTab, SleepTick, SleepTimer, StatsRange, Thumbnail, Track, VideoType,
    WatchEndpoint, active_line_index, best_thumbnail, builtin_eq_presets, clock, fast_endpoint,
    is_podcast_track, line_up_video_offset, load_config, normalize_playlist_id, nudge_offset_wide,
    parse_duration_str, parse_ytm_url, safe_filename, save_config,
};
use ytmusic_integrations::{IntegrationEvent, IntegrationManager, PairingDecision};
use ytmusic_ui::overlays::lyric_card::{MAX_LYRIC_CARD_LINES, render_lyric_card_png};
use ytmusic_ui::overlays::sound_panel::SOUND_PRESET_NAME_INPUT_ID;
use ytmusic_ui::shell::side_panel::LYRICS_SCROLLABLE_ID;
use ytmusic_ui::shell::top_bar::SEARCH_INPUT_ID;
use ytmusic_ui::views::stage::STAGE_LYRICS_SCROLL_ID;
use ytmusic_ui::widgets::controls::format_keybind;
use ytmusic_ui::widgets::media::Toast;
use ytmusic_ui::widgets::overlays::{
    COMMAND_PALETTE_INPUT_ID, MODAL_PLAYLIST_FILTER_INPUT_ID, MODAL_PLAYLIST_TITLE_INPUT_ID,
    ModalKind,
};
use ytmusic_ui::widgets::track_table::{SortDir, TrackSort};
use ytmusic_ui::{
    ContextMenuState, HotkeySlot, MAIN_SCROLLABLE_ID, Palette, Seed, UiMessage, UiState,
    color_to_f32, filtered_palette_commands, main_window_view, miniplayer_view,
    seed_from_image_bytes, seed_from_rgba,
};

const MAX_HISTORY_LEN: usize = 64;
const MAX_ARTWORK_BYTES_CACHE: usize = 24;
const GLOW_CROSSFADE_SECS: f32 = 1.4;
const STAGE_IDLE_TIMEOUT: Duration = Duration::from_millis(3200);
const TOAST_LIFETIME: Duration = Duration::from_millis(4500);
const PLAY_RECORD_THRESHOLD_SECS: f64 = 20.0;
const INTEGRATION_PROGRESS_THROTTLE: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
struct AwaitedCover {
    for_track: bool,
    /// The page that wants it.
    for_page: Option<u64>,
}

/// Command-line launch options parsed in `main.rs` and passed into [`YtMusicApp::boot`].
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub force_offline: bool,
    pub verify_screenshots: Option<PathBuf>,
    pub initial_url: Option<String>,
}

#[derive(Debug, Clone)]
enum PendingConfirm {
    DeletePlaylist {
        playlist_id: String,
        title: String,
    },
    RemoveDownloadedCollection {
        collection_id: String,
        title: String,
    },
}

#[derive(Debug, Clone)]
enum ToastActionKind {
    Navigate(Route),
    OpenSignIn,
}

/// Native multi-window Iced 0.14 application state machine for YTMusic.
pub struct YtMusicApp {
    services: Services,
    ui: UiState,
    queue: QueueManager,
    settler: Settler,
    ab_loop: AbLoop,
    sleep: SleepTimer,
    history_back: Vec<Route>,
    history_fwd: Vec<Route>,
    page_gen: u64,
    playback_gen: u64,
    counterpart_segments: HashMap<String, (String, Vec<Segment>)>,
    last_play_tick: Option<Instant>,
    accumulated_play_secs: f64,
    recorded_current_play: bool,
    pending_lastfm_token: Option<String>,
    pending_confirm: Option<PendingConfirm>,
    signin_cancel: Option<Arc<AtomicBool>>,
    stage_last_activity: Instant,
    lyrics_scroll_target_y: f32,
    last_programmatic_lyric_scroll: Option<Instant>,
    next_toast_id: u64,
    last_anim_instant: Option<Instant>,
    artwork_bytes_cache: HashMap<String, Vec<u8>>,
    /// Covers that light a track or a page, but were already on their way as an ordinary picture.
    awaited_covers: HashMap<String, AwaitedCover>,
    page_cache_mem: HashMap<String, Page>,
    prev_seed: Seed,
    display_seed: Seed,
    target_seed: Seed,
    seed_blend: f32,

    // Multi-window lifecycle
    main_window: Option<window::Id>,
    mini_window: Option<window::Id>,
    closing_app: bool,

    // Playback, lyrics, related & integration coordination
    pending_stream_autoplay: bool,
    pending_stream_start_secs: f64,
    pending_playlist_start: Option<String>,
    current_lyrics_browse_id: Option<String>,
    current_related_browse_id: Option<String>,
    current_video_url: Option<String>,
    current_video_headers: Vec<(String, String)>,
    preloaded_next_video_id: Option<String>,
    last_integration_push: Option<Instant>,
    config_dirty: bool,
    toast_actions: HashMap<u64, ToastActionKind>,
    toast_deadlines: HashMap<u64, Instant>,

    // Automated visual verification (--verify-screenshots)
    verify_dir: Option<PathBuf>,
    verify_started: bool,
}

impl YtMusicApp {
    pub fn boot(opts: LaunchOptions) -> (Self, Task<AppMessage>) {
        let paths = AppPaths::resolve().expect("failed to resolve YTMusic application paths");
        let mut config = load_config(&paths);
        if opts.force_offline || opts.verify_screenshots.is_some() {
            config.downloads.offline_mode = true;
        }

        let services =
            Services::boot(&config).expect("failed to initialize YTMusic runtime services");

        let initial_vol = config.window.last_volume.clamp(0.0, 1.0);
        services.audio.send(AudioCommand::SetVolume(initial_vol));
        services.audio.send(AudioCommand::SetMuted(false));
        services
            .audio
            .send(AudioCommand::ApplySound(config.sound.clone()));
        services.audio.send(AudioCommand::SetSpectrumActive(false));

        let pins = services.storage.list_pins().unwrap_or_default();
        let search_history = services.storage.list_search_history(20).unwrap_or_default();
        let eq_presets = services
            .storage
            .list_eq_presets()
            .unwrap_or_else(|_| builtin_eq_presets());
        let downloads_snap = services.downloads.snapshot();
        let autostart_enabled = IntegrationManager::is_autostart_enabled();
        let lastfm_connected = ytmusic_integrations::is_lastfm_connected();

        let (main_w, main_h, maximized) = if opts.verify_screenshots.is_some() {
            (1380.0_f32, 880.0_f32, false)
        } else {
            (
                config.window.width.clamp(760.0, 3840.0),
                config.window.height.clamp(540.0, 2160.0),
                config.window.maximized,
            )
        };

        let mut ui = UiState {
            config: config.clone(),
            viewport_w: main_w,
            viewport_h: main_h,
            miniplayer_size: (
                config.window.mini_width.clamp(200.0, 900.0),
                config.window.mini_height.clamp(96.0, 900.0),
            ),
            pins,
            downloads: downloads_snap,
            ..UiState::default()
        };
        ui.player.volume = initial_vol;
        ui.search.history = search_history;
        ui.sound.presets = eq_presets;
        ui.account.signed_in = services.client.is_signed_in();
        ui.integrations.autostart_enabled = autostart_enabled;
        ui.integrations.lastfm_connected = lastfm_connected;
        ui.palette = Palette::from_scheme(
            Seed::DEFAULT,
            config.appearance.scheme,
            true,
            config.appearance.colour_from_artwork,
        );

        let main_settings = window::Settings {
            size: Size::new(main_w, main_h),
            min_size: Some(Size::new(760.0, 540.0)),
            maximized,
            decorations: false,
            icon: create_app_icon(),
            platform_specific: platform_window_settings(),
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        ui.window_maximized = maximized;
        let (main_id, open_main_task) = window::open(main_settings);

        let now = Instant::now();
        let mut app = Self {
            services,
            ui,
            queue: QueueManager::new(),
            settler: Settler::new(),
            ab_loop: AbLoop::new(),
            sleep: SleepTimer::new(),
            history_back: Vec::new(),
            history_fwd: Vec::new(),
            page_gen: 0,
            playback_gen: 0,
            counterpart_segments: HashMap::new(),
            last_play_tick: None,
            accumulated_play_secs: 0.0,
            recorded_current_play: false,
            pending_lastfm_token: None,
            pending_confirm: None,
            signin_cancel: None,
            stage_last_activity: now,
            lyrics_scroll_target_y: 0.0,
            last_programmatic_lyric_scroll: None,
            next_toast_id: 1,
            last_anim_instant: None,
            artwork_bytes_cache: HashMap::new(),
            awaited_covers: HashMap::new(),
            page_cache_mem: HashMap::new(),
            prev_seed: Seed::DEFAULT,
            display_seed: Seed::DEFAULT,
            target_seed: Seed::DEFAULT,
            seed_blend: 1.0,
            main_window: Some(main_id),
            mini_window: None,
            closing_app: false,
            pending_stream_autoplay: true,
            pending_stream_start_secs: 0.0,
            pending_playlist_start: None,
            current_lyrics_browse_id: None,
            current_related_browse_id: None,
            current_video_url: None,
            current_video_headers: Vec::new(),
            preloaded_next_video_id: None,
            last_integration_push: None,
            config_dirty: false,
            toast_actions: HashMap::new(),
            toast_deadlines: HashMap::new(),
            verify_dir: opts.verify_screenshots.clone(),
            verify_started: false,
        };

        app.sync_integration_health_from_lock();
        app.populate_local_download_covers();

        let mut tasks = vec![
            open_main_task.map(AppMessage::WindowOpened),
            system::theme().map(AppMessage::SystemThemeDetected),
        ];

        if let Some(ref verify_dir) = opts.verify_screenshots {
            let _ = std::fs::create_dir_all(verify_dir);
            app.setup_verify_mode_fixtures();
            return (app, batch_tasks(tasks));
        }

        // Detect fallback yt-dlp download engine in background
        let dl_mgr = app.services.downloads.clone();
        tasks.push(Task::perform(
            async move {
                let _ = dl_mgr.detect_engine().await;
                dl_mgr.snapshot()
            },
            AppMessage::DownloadsSnapshot,
        ));

        // Fetch signed-in YouTube Music account profile
        let client_for_acct = app.services.client.clone();
        tasks.push(Task::perform(
            services::fetch_account(client_for_acct),
            AppMessage::AccountLoaded,
        ));

        // Optional read-only GitHub Releases update check
        if app.ui.config.integrations.check_for_updates && !app.ui.config.downloads.offline_mode {
            let http = app.services.http.clone();
            tasks.push(Task::perform(
                async move {
                    ytmusic_integrations::check_for_updates(&http, env!("CARGO_PKG_VERSION")).await
                },
                AppMessage::UpdateCheckFinished,
            ));
        }

        // Enqueue pinned sidebar artwork
        app.enqueue_pin_images(&mut tasks);

        // Handle optional positional YouTube Music URL or default to Home
        let mut navigated = false;
        if let Some(raw_url) = opts.initial_url.as_deref()
            && let Some(endpoint) = parse_ytm_url(raw_url)
        {
            match endpoint {
                Endpoint::Browse(target) => {
                    tasks.push(app.navigate_to(Route::Browse { target }, false));
                    navigated = true;
                }
                Endpoint::Watch(ep) => {
                    tasks.push(app.navigate_to(Route::Home, false));
                    tasks.push(app.play_watch_endpoint(ep, true));
                    navigated = true;
                }
            }
        }

        if !navigated {
            tasks.push(app.navigate_to(Route::Home, false));
            if app.ui.config.playback.continue_where_left_off
                && let Some(last_vid) = app.ui.config.window.last_video_id.clone()
                && !last_vid.trim().is_empty()
            {
                let can_restore = !app.ui.config.downloads.offline_mode
                    || app
                        .services
                        .downloads
                        .resolve_local_file(&last_vid)
                        .is_some();
                if can_restore {
                    let ep = WatchEndpoint {
                        video_id: Some(last_vid),
                        playlist_id: app.ui.config.window.last_playlist_id.clone(),
                        params: None,
                        index: None,
                    };
                    let autoplay = !app.ui.config.playback.continue_paused;
                    tasks.push(app.play_watch_endpoint(ep, autoplay));
                }
            }
        }

        (app, batch_tasks(tasks))
    }

    pub fn title(&self, window_id: window::Id) -> String {
        if Some(window_id) == self.mini_window {
            return "YTMusic Miniplayer".to_string();
        }
        if self.ui.is_playing()
            && let Some(track) = self.ui.player.track.as_ref()
        {
            let artist = track_display_artist(track);
            if artist.is_empty() {
                return format!("{} · YTMusic", track.title);
            }
            return format!("{} — {} · YTMusic", track.title, artist);
        }
        "YTMusic".to_string()
    }

    pub fn theme(&self, window_id: window::Id) -> Theme {
        if Some(window_id) == self.mini_window {
            let seed = if self.ui.config.appearance.colour_from_artwork {
                self.ui.track_seed
            } else {
                Seed::DEFAULT
            };
            return Palette::forced_dark(seed).iced_theme();
        }
        if self.ui.stage.open {
            return Palette::forced_dark(self.ui.track_seed).iced_theme();
        }
        self.ui.palette.iced_theme()
    }

    pub fn subscription(&self) -> Subscription<AppMessage> {
        let lyrics_gliding = !self.ui.lyrics.manual_scroll
            && self.visible_lyrics_scroller().is_some()
            && (self.ui.lyrics.scroll_y - self.lyrics_scroll_target_y).abs() > 0.5;
        let animate_frames = self.ui.stage.open
            || self.ui.stage.glow_blend < 1.0
            || self.ui.page_ambient_blend < 1.0
            || self.ui.room_ambient_blend < 1.0
            || self.seed_blend < 1.0
            || lyrics_gliding
            || (self.ui.is_playing() && self.verify_dir.is_none());
        let need_periodic_tick = self.sleep.is_active()
            || !self.ui.toasts.is_empty()
            || self.config_dirty
            || (self.ui.is_playing() && self.verify_dir.is_none());
        subscriptions::build_subscriptions(animate_frames, need_periodic_tick)
    }

    pub fn view(&self, window_id: window::Id) -> Element<'_, AppMessage> {
        if Some(window_id) == self.mini_window {
            miniplayer_view(&self.ui).map(AppMessage::Ui)
        } else {
            main_window_view(&self.ui).map(AppMessage::Ui)
        }
    }

    pub fn update(&mut self, message: AppMessage) -> Task<AppMessage> {
        match message {
            AppMessage::Ui(ui_msg) => self.handle_ui(ui_msg),

            AppMessage::WindowOpened(id) => self.handle_window_opened(id),

            AppMessage::WindowResized(id, size) => {
                if Some(id) == self.main_window {
                    self.ui.viewport_w = size.width;
                    self.ui.viewport_h = size.height;
                    if self.verify_dir.is_none() {
                        self.ui.config.window.width = size.width;
                        self.ui.config.window.height = size.height;
                        self.config_dirty = true;
                    }
                    return window::is_maximized(id).map(AppMessage::WindowMaximizedChecked);
                } else if Some(id) == self.mini_window {
                    self.ui.miniplayer_size = (size.width, size.height);
                    if self.verify_dir.is_none() {
                        self.ui.config.window.mini_width = size.width;
                        self.ui.config.window.mini_height = size.height;
                        self.config_dirty = true;
                    }
                }
                Task::none()
            }

            AppMessage::WindowMaximizedChecked(is_max) => {
                self.ui.window_maximized = is_max;
                if self.verify_dir.is_none() && self.ui.config.window.maximized != is_max {
                    self.ui.config.window.maximized = is_max;
                    self.config_dirty = true;
                }
                Task::none()
            }

            AppMessage::WindowCloseRequested(id) => self.handle_window_close_requested(id),

            AppMessage::WindowClosed(id) => {
                if Some(id) == self.mini_window {
                    self.mini_window = None;
                    self.ui.miniplayer_open = false;
                } else if Some(id) == self.main_window {
                    self.main_window = None;
                    if self.closing_app {
                        return iced::exit();
                    }
                }
                Task::none()
            }

            AppMessage::SystemThemeDetected(mode) => {
                let dark = !matches!(mode, theme::Mode::Light);
                self.ui.system_dark = dark;
                if self.verify_dir.is_none() {
                    self.rebuild_palette();
                }
                Task::none()
            }

            AppMessage::KeyPressed(key, modifiers) => self.handle_key_pressed(key, modifiers),

            AppMessage::AnimationTick(now) => self.handle_animation_tick(now),

            AppMessage::PeriodicTick(now) => self.handle_periodic_tick(now),

            AppMessage::Audio(ev) => self.handle_audio_event(ev),

            AppMessage::Integration(ev) => self.handle_integration_event(ev),

            AppMessage::DownloadsSnapshot(snap) => {
                if self.verify_dir.is_some() {
                    return Task::none();
                }
                self.ui.downloads = snap;
                self.populate_local_download_covers();
                Task::none()
            }

            AppMessage::PageLoaded {
                generation,
                route,
                result,
            } => self.handle_page_loaded(generation, route, result),

            AppMessage::MoreLoaded { generation, result } => {
                self.handle_more_loaded(generation, result)
            }

            AppMessage::RelatedLoaded { video_id, result } => {
                if self
                    .ui
                    .player
                    .track
                    .as_ref()
                    .is_some_and(|t| t.id == video_id)
                {
                    self.ui.related_loading = false;
                    if let Ok(page) = result {
                        let mut tasks = Vec::new();
                        self.enqueue_page_images(&page, false, &mut tasks);
                        self.ui.related_page = Some(page);
                        return batch_tasks(tasks);
                    }
                }
                Task::none()
            }

            AppMessage::SuggestionsLoaded { query, result } => {
                if self.ui.search.input.trim() == query.trim() {
                    self.ui.search.loading_suggestions = false;
                    if let Ok(suggestions) = result {
                        let mut tasks = Vec::new();
                        for s in &suggestions {
                            if let Some(item) = s.item.as_ref()
                                && let Some(url) = best_thumbnail(&item.thumbs, 72)
                            {
                                self.enqueue_image_fetch(url.to_owned(), false, false, &mut tasks);
                            }
                        }
                        self.ui.search.suggestions = suggestions;
                        return batch_tasks(tasks);
                    }
                }
                Task::none()
            }

            AppMessage::AccountLoaded(account) => {
                let mut tasks = Vec::new();
                if let Some(url) = account.avatar.as_deref() {
                    self.enqueue_image_fetch(url.to_owned(), false, false, &mut tasks);
                }
                let signed_in = account.signed_in;
                self.ui.account = account;
                if signed_in {
                    tasks.push(self.fetch_all_sidebar_library());
                } else {
                    self.ui.sidebar_library.playlists.clear();
                    self.ui.sidebar_library.albums.clear();
                    self.ui.sidebar_library.artists.clear();
                    self.ui.sidebar_library.loading = false;
                }
                batch_tasks(tasks)
            }

            AppMessage::SidebarLibraryLoaded { tab, result } => {
                self.ui.sidebar_library.loading = false;
                if let Ok(page) = result {
                    let mut tasks = Vec::new();
                    self.apply_sidebar_library_page(tab, &page, &mut tasks);
                    return batch_tasks(tasks);
                }
                Task::none()
            }

            AppMessage::QueueLoaded { generation, parsed } => {
                self.handle_queue_loaded(generation, parsed)
            }

            AppMessage::StreamResolved {
                generation,
                video_id,
                result,
            } => self.handle_stream_resolved(generation, video_id, result),

            AppMessage::LyricsLoaded {
                video_id,
                lyrics,
                offset_secs,
            } => {
                if self.ui.lyrics.video_id.as_deref() == Some(video_id.as_str()) {
                    self.ui.lyrics.loading = false;
                    self.ui.lyrics.offset_secs = offset_secs;
                    self.ui.lyrics.manual_scroll = false;
                    self.ui.lyrics.scroll_y = 0.0;
                    self.lyrics_scroll_target_y = 0.0;
                    self.ui.lyrics.active_line = lyrics.as_ref().and_then(|l| {
                        active_line_index(&l.lines, self.ui.effective_position(), offset_secs)
                    });
                    self.ui.lyrics.lyrics = lyrics;
                    return self.sync_lyrics_scroll(true);
                }
                Task::none()
            }

            AppMessage::ImageFetched {
                url,
                bytes,
                is_track_cover,
                is_page_cover,
                page_gen,
            } => {
                self.handle_image_fetched(url, bytes, is_track_cover, is_page_cover, page_gen);
                Task::none()
            }

            AppMessage::PlaylistOptionsLoaded { video_id, result } => {
                let mut urls_to_fetch = Vec::new();
                if let Some(ModalKind::AddToPlaylist {
                    video_id: modal_vid,
                    options,
                    loading,
                    error,
                    ..
                }) = self.ui.modal.as_mut()
                    && *modal_vid == video_id
                {
                    *loading = false;
                    match result {
                        Ok(opts) => {
                            for opt in &opts {
                                if let Some(url) = best_thumbnail(&opt.thumbs, 72) {
                                    urls_to_fetch.push(url.to_owned());
                                }
                            }
                            *options = opts;
                            *error = None;
                        }
                        Err(err) => {
                            *error = Some(err);
                        }
                    }
                }
                let mut tasks = Vec::new();
                for url in urls_to_fetch {
                    self.enqueue_image_fetch(url, false, false, &mut tasks);
                }
                batch_tasks(tasks)
            }

            AppMessage::MutationFinished {
                result,
                refresh_page,
            } => {
                match result {
                    Ok(msg) => {
                        if matches!(
                            self.ui.modal,
                            Some(
                                ModalKind::CreatePlaylist { .. } | ModalKind::RenamePlaylist { .. }
                            )
                        ) {
                            self.ui.modal = None;
                        }
                        if !msg.is_empty() {
                            self.push_info_toast(msg);
                        }
                        if refresh_page {
                            let mut tasks = vec![self.refresh_current_route(true)];
                            if self.ui.account.signed_in {
                                tasks.push(self.fetch_all_sidebar_library());
                            }
                            return batch_tasks(tasks);
                        }
                    }
                    Err(err) => match self.ui.modal.as_mut() {
                        Some(
                            ModalKind::CreatePlaylist { busy, error, .. }
                            | ModalKind::RenamePlaylist { busy, error, .. },
                        ) => {
                            *busy = false;
                            *error = Some(err);
                        }
                        _ => {
                            self.push_error_toast(err);
                        }
                    },
                }
                Task::none()
            }

            AppMessage::ListeningLoaded {
                range,
                include_podcasts,
                summary,
            } => {
                if self.ui.listening.range == range
                    && self.ui.listening.include_podcasts == include_podcasts
                {
                    let mut tasks = Vec::new();
                    let top_thumb = summary
                        .top_tracks
                        .first()
                        .and_then(|t| t.thumb.as_deref())
                        .map(str::to_owned);
                    for ranked in summary
                        .top_tracks
                        .iter()
                        .chain(summary.top_artists.iter())
                        .chain(summary.top_albums.iter())
                    {
                        if let Some(url) = ranked.thumb.as_deref() {
                            let is_page_cover = top_thumb.as_deref() == Some(url);
                            self.enqueue_image_fetch(
                                url.to_owned(),
                                false,
                                is_page_cover,
                                &mut tasks,
                            );
                        }
                    }
                    self.ui.listening.summary = summary;
                    self.ui.listening.loading = false;
                    return batch_tasks(tasks);
                }
                Task::none()
            }

            AppMessage::SignInFinished(result) => self.handle_sign_in_finished(result),

            AppMessage::LastFmTokenReady(result) => {
                match result {
                    Ok((token, auth_url)) => {
                        self.pending_lastfm_token = Some(token);
                        self.ui.integrations.lastfm_auth_pending = true;
                        self.ui.integrations.lastfm_err = None;
                        if let Err(err) = open::that(&auth_url) {
                            self.ui.integrations.lastfm_err = Some(format!(
                                "Could not open browser automatically ({err}). Visit {auth_url}"
                            ));
                        } else {
                            self.push_info_toast(
                                "Approve access on Last.fm, then click Complete connection.",
                            );
                        }
                    }
                    Err(err) => {
                        self.ui.integrations.lastfm_auth_pending = false;
                        self.ui.integrations.lastfm_err = Some(err);
                    }
                }
                Task::none()
            }

            AppMessage::LastFmSessionReady(result) => {
                match result {
                    Ok((_session_key, username)) => {
                        self.pending_lastfm_token = None;
                        self.ui.integrations.lastfm_auth_pending = false;
                        self.ui.integrations.lastfm_connected = true;
                        self.ui.integrations.lastfm_err = None;
                        self.ui.config.integrations.lastfm_username = Some(username.clone());
                        self.ui.config.integrations.lastfm_enabled = true;
                        self.persist_config();
                        self.push_info_toast(format!("Connected Last.fm as {username}"));
                        return self.apply_integrations_config();
                    }
                    Err(err) => {
                        self.ui.integrations.lastfm_err = Some(err);
                    }
                }
                Task::none()
            }

            AppMessage::UpdateCheckFinished(result) => {
                self.ui.integrations.update_checking = false;
                match result {
                    Ok(Some(info)) => {
                        let ver = info.version.clone();
                        self.ui.integrations.update_info = Some(info);
                        self.ui.integrations.update_status =
                            Some(format!("Version {ver} is available."));
                        self.push_action_toast(
                            format!("YTMusic {ver} is available"),
                            "View",
                            ToastActionKind::Navigate(Route::Settings {
                                tab: SettingsTab::About,
                            }),
                        );
                    }
                    Ok(None) => {
                        self.ui.integrations.update_info = None;
                        self.ui.integrations.update_status = Some("You're up to date.".into());
                    }
                    Err(err) => {
                        self.ui.integrations.update_status =
                            Some(format!("Update check failed: {err}"));
                    }
                }
                Task::none()
            }

            AppMessage::DownloadsDirPicked(path_opt) => {
                let Some(path) = path_opt else {
                    return Task::none();
                };
                self.ui.config.downloads.directory = Some(path.to_string_lossy().into_owned());
                self.persist_config();
                let dl = self.services.downloads.clone();
                let display_path = path.display().to_string();
                Task::perform(
                    async move {
                        dl.set_directory(path)
                            .await
                            .map(|()| format!("Download folder updated to {display_path}"))
                            .map_err(|e| format!("Failed to update download folder: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: false,
                    },
                )
            }

            AppMessage::LyricCardSaved(result) => {
                self.ui.lyrics.card_exporting = false;
                match result {
                    Ok(msg) => {
                        if !msg.is_empty() {
                            self.ui.lyrics.card_picker_open = false;
                            self.ui.lyrics.card_selected_lines.clear();
                            self.push_info_toast(msg);
                        }
                    }
                    Err(err) => {
                        self.push_error_toast(err);
                    }
                }
                Task::none()
            }

            AppMessage::VerifyStep(step) => self.handle_verify_step(step),

            AppMessage::ScreenshotCaptured { name, screenshot } => {
                self.handle_screenshot_captured(name, screenshot)
            }
        }
    }

    // -----------------------------------------------------------------------
    // UI Message Dispatcher (ALL UiMessage Variants)
    // -----------------------------------------------------------------------

    fn handle_ui(&mut self, msg: UiMessage) -> Task<AppMessage> {
        // Any context-menu action closes the open menu first
        if !matches!(
            msg,
            UiMessage::OpenItemContextMenu { .. } | UiMessage::OpenQueueContextMenu { .. }
        ) {
            self.ui.context_menu = None;
        }

        match msg {
            // -- Navigation & Chrome --
            UiMessage::Navigate(route) => self.navigate_to(route, true),

            UiMessage::OpenBrowse(target) => self.navigate_to(Route::Browse { target }, true),

            UiMessage::SelectChip(target) => {
                let route = if matches!(self.ui.route, Route::Search { .. }) {
                    Route::Search {
                        query: target.id,
                        params: target.params,
                    }
                } else if target.id == "FEmusic_home" && target.params.is_none() {
                    Route::Home
                } else if target.id == "FEmusic_explore" && target.params.is_none() {
                    Route::Explore
                } else {
                    Route::Browse { target }
                };
                self.navigate_to(route, true)
            }

            UiMessage::GoBack => {
                if let Some(prev) = self.history_back.pop() {
                    self.history_fwd.push(self.ui.route.clone());
                    return self.navigate_to(prev, false);
                }
                Task::none()
            }

            UiMessage::GoForward => {
                if let Some(next) = self.history_fwd.pop() {
                    self.history_back.push(self.ui.route.clone());
                    return self.navigate_to(next, false);
                }
                Task::none()
            }

            UiMessage::RefreshPage => self.refresh_current_route(true),

            UiMessage::LoadMorePage => self.load_more_current_page(),

            UiMessage::ToggleSidebarSlim => {
                self.ui.config.appearance.sidebar_slim = !self.ui.config.appearance.sidebar_slim;
                self.persist_config();
                Task::none()
            }

            UiMessage::SidebarSetTab(tab) => {
                self.ui.sidebar_library.tab = tab;
                if self.ui.account.signed_in
                    && self.ui.sidebar_library.active_items().is_empty()
                    && !self.ui.sidebar_library.loading
                {
                    return self.fetch_sidebar_library_tab(tab);
                }
                Task::none()
            }

            UiMessage::SidebarToggleFilter => {
                self.ui.sidebar_library.filtering = !self.ui.sidebar_library.filtering;
                if !self.ui.sidebar_library.filtering {
                    self.ui.sidebar_library.filter.clear();
                }
                Task::none()
            }

            UiMessage::SidebarFilterChanged(value) => {
                self.ui.sidebar_library.filter = value;
                Task::none()
            }

            UiMessage::ShelfScroll { id, delta } => {
                operation::scroll_by(widget::Id::from(id), AbsoluteOffset { x: delta, y: 0.0 })
            }

            UiMessage::ToggleSidePanel => {
                self.ui.config.appearance.panel_open = !self.ui.config.appearance.panel_open;
                self.sync_audio_spectrum_and_video();
                self.persist_config();
                Task::none()
            }

            UiMessage::SelectPanelTab(tab) => {
                self.ui.config.appearance.panel_tab = tab;
                self.ui.config.appearance.panel_open = true;
                self.sync_audio_spectrum_and_video();
                self.persist_config();
                if tab == PanelTab::Related
                    && self.ui.related_page.is_none()
                    && !self.ui.related_loading
                {
                    return self.fetch_related_for_current();
                }
                if tab == PanelTab::Lyrics {
                    self.ui.lyrics.manual_scroll = false;
                    return self.sync_lyrics_scroll(true);
                }
                Task::none()
            }

            UiMessage::OpenStage(open) => {
                self.ui.stage.open = open;
                self.ui.stage.resting = false;
                self.stage_last_activity = Instant::now();
                self.sync_audio_spectrum_and_video();
                self.ui.lyrics.manual_scroll = false;
                self.sync_lyrics_scroll(true)
            }

            UiMessage::ToggleMiniplayer => self.toggle_miniplayer(),

            UiMessage::ToggleMiniplayerAlwaysOnTop => {
                self.ui.config.window.mini_always_on_top =
                    !self.ui.config.window.mini_always_on_top;
                self.persist_config();
                if let Some(id) = self.mini_window {
                    let level = if self.ui.config.window.mini_always_on_top {
                        window::Level::AlwaysOnTop
                    } else {
                        window::Level::Normal
                    };
                    return window::set_level(id, level);
                }
                Task::none()
            }

            UiMessage::WindowDrag => {
                if let Some(id) = self.main_window {
                    return window::drag(id);
                }
                Task::none()
            }

            UiMessage::WindowDragResize(dir) => {
                if let Some(id) = self.main_window {
                    return window::drag_resize(id, dir);
                }
                Task::none()
            }

            UiMessage::WindowMinimize => {
                if let Some(id) = self.main_window {
                    return window::minimize(id, true);
                }
                Task::none()
            }

            UiMessage::WindowToggleMaximize => {
                if let Some(id) = self.main_window {
                    self.ui.window_maximized = !self.ui.window_maximized;
                    return Task::batch([
                        window::toggle_maximize(id),
                        window::is_maximized(id).map(AppMessage::WindowMaximizedChecked),
                    ]);
                }
                Task::none()
            }

            UiMessage::WindowClose => {
                if let Some(id) = self.main_window {
                    return self.handle_window_close_requested(id);
                }
                Task::none()
            }

            UiMessage::WindowShowSystemMenu => {
                if let Some(id) = self.main_window {
                    return window::show_system_menu(id);
                }
                Task::none()
            }

            UiMessage::MiniplayerDrag => {
                if let Some(id) = self.mini_window {
                    return window::drag(id);
                }
                Task::none()
            }

            UiMessage::MiniplayerDragResize(dir) => {
                if let Some(id) = self.mini_window {
                    return window::drag_resize(id, dir);
                }
                Task::none()
            }

            UiMessage::OpenUrlExternal(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    if let Err(err) = open::that(&url) {
                        self.push_error_toast(format!("Could not open URL: {err}"));
                    }
                } else {
                    self.push_error_toast("Blocked unsupported URL scheme.");
                }
                Task::none()
            }

            // -- Search --
            UiMessage::SearchInputChanged(input) => {
                self.ui.search.input = input.clone();
                self.ui.search.focused = true;
                if input.trim().len() < 2 || self.ui.config.downloads.offline_mode {
                    self.ui.search.suggestions.clear();
                    self.ui.search.loading_suggestions = false;
                    return Task::none();
                }
                self.ui.search.loading_suggestions = true;
                let client = self.services.client.clone();
                let query = input;
                Task::perform(
                    services::fetch_suggestions_list(client, query.clone()),
                    move |result| AppMessage::SuggestionsLoaded { query, result },
                )
            }

            UiMessage::SearchFocusChanged(focused) => {
                self.ui.search.focused = focused;
                Task::none()
            }

            UiMessage::SearchSubmit => {
                let query = self.ui.search.input.trim().to_owned();
                if query.is_empty() {
                    return Task::none();
                }
                self.submit_search_query(query)
            }

            UiMessage::SearchPickSuggestion(query) => {
                self.ui.search.input = query.clone();
                self.submit_search_query(query)
            }

            UiMessage::SearchPickItem(item) => {
                self.ui.search.focused = false;
                if item.kind.is_playable_track() && !item.unavailable {
                    return self.handle_ui(UiMessage::PlayItem {
                        context_items: vec![item.clone()],
                        playlist_id: item.playlist_id.clone(),
                        item,
                    });
                }
                if let Some(target) = item.browse {
                    return self.navigate_to(Route::Browse { target }, true);
                }
                if let Some(ep) = item.play {
                    return self.play_watch_endpoint(ep, true);
                }
                Task::none()
            }

            UiMessage::SearchRemoveHistory(query) => {
                let _ = self.services.storage.remove_search(&query);
                self.ui.search.history = self
                    .services
                    .storage
                    .list_search_history(20)
                    .unwrap_or_default();
                Task::none()
            }

            UiMessage::SearchClearHistory => {
                let _ = self.services.storage.clear_search_history();
                self.ui.search.history.clear();
                Task::none()
            }

            // -- Playback & Transport --
            UiMessage::TogglePlayPause => self.toggle_play_pause(),

            UiMessage::NextTrack => {
                if let Some(next) = self.queue.step_next().cloned() {
                    let idx = self.queue.current_index;
                    let pid = self.queue.playlist_id.clone();
                    return self.start_playback(next.track, None, idx, pid, true, false);
                }
                Task::none()
            }

            UiMessage::PreviousTrack => match self.queue.step_prev(self.ui.effective_position()) {
                PrevAction::RestartCurrent => self.seek_to(0.0),
                PrevAction::SwitchTo(idx) => {
                    if let Some(item) = self.queue.items.get(idx).cloned() {
                        let pid = self.queue.playlist_id.clone();
                        return self.start_playback(item.track, None, Some(idx), pid, true, false);
                    }
                    Task::none()
                }
                PrevAction::None => Task::none(),
            },

            UiMessage::ScrubPreview(secs) => {
                if secs.is_finite() {
                    self.ui.scrub_preview_secs = Some(secs.max(0.0));
                }
                Task::none()
            }

            UiMessage::SeekCommit(secs) => {
                self.ui.scrub_preview_secs = None;
                self.seek_to(secs)
            }

            UiMessage::SetVolume(vol) => {
                let clamped = if vol.is_finite() {
                    vol.clamp(0.0, 1.0)
                } else {
                    self.ui.player.volume
                };
                self.ui.player.volume = clamped;
                self.ui.config.window.last_volume = clamped;
                if clamped > 0.0 && self.ui.player.muted {
                    self.ui.player.muted = false;
                    self.services.audio.send(AudioCommand::SetMuted(false));
                }
                self.services.audio.send(AudioCommand::SetVolume(clamped));
                Task::none()
            }

            UiMessage::CommitVolume => {
                self.persist_config();
                self.push_integration_snapshot()
            }

            UiMessage::ToggleMute => {
                self.ui.player.muted = !self.ui.player.muted;
                self.services
                    .audio
                    .send(AudioCommand::SetMuted(self.ui.player.muted));
                self.push_integration_snapshot()
            }

            UiMessage::ToggleVolumePopover => {
                self.ui.volume_popover_open = !self.ui.volume_popover_open;
                Task::none()
            }

            UiMessage::ToggleShuffle => {
                let seed = current_entropy_seed();
                self.queue.toggle_shuffle(seed);
                self.sync_queue_to_ui();
                self.push_integration_snapshot()
            }

            UiMessage::CycleRepeat => {
                let mode = self.queue.cycle_repeat();
                self.ui.player.repeat = mode;
                self.push_integration_snapshot()
            }

            UiMessage::PlayItem {
                item,
                context_items,
                playlist_id,
            } => self.play_catalog_item(item, context_items, playlist_id),

            UiMessage::PlayWatchEndpoint(ep) => self.play_watch_endpoint(ep, true),

            UiMessage::PlayCollection { shuffle } => self.play_current_collection(shuffle),

            UiMessage::PlayQueueIndex(idx) => {
                if let Some(qitem) = self.queue.items.get(idx).cloned() {
                    self.queue.current_index = Some(idx);
                    let pid = self.queue.playlist_id.clone();
                    return self.start_playback(qitem.track, None, Some(idx), pid, true, false);
                }
                Task::none()
            }

            UiMessage::PlayNextItem(item) => {
                if let Some(mut qitem) = QueueManager::queue_item_from_item(&item) {
                    self.enrich_track_local(&mut qitem.track);
                    self.queue.play_next(qitem);
                    self.sync_queue_to_ui();
                    self.push_info_toast(format!("Playing \"{}\" next", item.title));
                    return self.push_integration_snapshot();
                }
                Task::none()
            }

            UiMessage::AddToQueueItem(item) => {
                if let Some(mut qitem) = QueueManager::queue_item_from_item(&item) {
                    self.enrich_track_local(&mut qitem.track);
                    self.queue.add_to_queue(qitem);
                    self.sync_queue_to_ui();
                    self.push_info_toast(format!("Added \"{}\" to queue", item.title));
                    return self.push_integration_snapshot();
                }
                Task::none()
            }

            UiMessage::QueueMoveItem { from, to } => {
                if self.queue.move_item(from, to) {
                    self.sync_queue_to_ui();
                    return self.push_integration_snapshot();
                }
                Task::none()
            }

            UiMessage::QueueRemoveIndex(idx) => {
                if self.queue.remove_item(idx).is_some() {
                    self.sync_queue_to_ui();
                    return self.push_integration_snapshot();
                }
                Task::none()
            }

            UiMessage::QueueClearUpcoming => {
                self.queue.clear_upcoming();
                self.sync_queue_to_ui();
                self.push_info_toast("Cleared upcoming queue");
                self.push_integration_snapshot()
            }

            UiMessage::StartRadio(ep) => self.play_watch_endpoint(ep, true),

            UiMessage::ToggleInlineVideo => {
                self.ui.show_inline_video = !self.ui.show_inline_video;
                self.sync_audio_spectrum_and_video();
                if self.ui.show_inline_video && self.current_video_url.is_none() {
                    return self.reload_current_with_video();
                }
                Task::none()
            }

            // -- Library, Likes, Subscriptions & Pins --
            UiMessage::ToggleLikeCurrent => {
                let Some(track) = self.ui.player.track.as_ref() else {
                    return Task::none();
                };
                let vid = track.id.clone();
                let current = self.ui.effective_like(&vid, track.like_status);
                let next = if current == LikeStatus::Like {
                    LikeStatus::Indifferent
                } else {
                    LikeStatus::Like
                };
                self.rate_video(vid, next)
            }

            UiMessage::ToggleDislikeCurrent => {
                let Some(track) = self.ui.player.track.as_ref() else {
                    return Task::none();
                };
                let vid = track.id.clone();
                let current = self.ui.effective_like(&vid, track.like_status);
                let next = if current == LikeStatus::Dislike {
                    LikeStatus::Indifferent
                } else {
                    LikeStatus::Dislike
                };
                self.rate_video(vid, next)
            }

            UiMessage::ToggleLikeVideo(video_id, next_status) => {
                self.rate_video(video_id, next_status)
            }

            UiMessage::ToggleSaveCollection => self.toggle_save_current_collection(),

            UiMessage::ToggleSubscribeArtist => self.toggle_subscribe_current_artist(),

            UiMessage::TogglePinCurrentHeader => self.toggle_pin_current_header(),

            UiMessage::TogglePinItem(item) => self.toggle_pin_item(item),

            UiMessage::RemovePin(id) => {
                let _ = self.services.storage.remove_pin(&id);
                self.ui.pins = self.services.storage.list_pins().unwrap_or_default();
                Task::none()
            }

            UiMessage::ReorderPin { from, to } => {
                let _ = self.services.storage.reorder_pin(from, to);
                self.ui.pins = self.services.storage.list_pins().unwrap_or_default();
                Task::none()
            }

            UiMessage::OpenCreatePlaylistModal => {
                if !self.require_signed_in_toast("create playlists") {
                    return Task::none();
                }
                self.ui.modal = Some(ModalKind::CreatePlaylist {
                    title: String::new(),
                    description: String::new(),
                    busy: false,
                    error: None,
                });
                operation::focus(widget::Id::new(MODAL_PLAYLIST_TITLE_INPUT_ID))
            }

            UiMessage::OpenRenamePlaylistModal {
                playlist_id,
                title,
                description,
            } => {
                if !self.require_signed_in_toast("rename playlists") {
                    return Task::none();
                }
                self.ui.modal = Some(ModalKind::RenamePlaylist {
                    playlist_id,
                    title,
                    description,
                    busy: false,
                    error: None,
                });
                operation::focus(widget::Id::new(MODAL_PLAYLIST_TITLE_INPUT_ID))
            }

            UiMessage::OpenAddToPlaylistModal { video_id, title } => {
                if !self.require_signed_in_toast("add tracks to playlists") {
                    return Task::none();
                }
                self.ui.modal = Some(ModalKind::AddToPlaylist {
                    track_title: title,
                    video_id: video_id.clone(),
                    filter: String::new(),
                    options: Vec::new(),
                    loading: true,
                    error: None,
                });
                let client = self.services.client.clone();
                let vid = video_id.clone();
                Task::batch([
                    operation::focus(widget::Id::new(MODAL_PLAYLIST_FILTER_INPUT_ID)),
                    Task::perform(
                        services::fetch_playlist_options_for_video(client, vid),
                        move |result| AppMessage::PlaylistOptionsLoaded { video_id, result },
                    ),
                ])
            }

            UiMessage::RequestDeletePlaylist { playlist_id, title } => {
                self.pending_confirm = Some(PendingConfirm::DeletePlaylist {
                    playlist_id,
                    title: title.clone(),
                });
                self.ui.modal = Some(ModalKind::Confirm {
                    title: "Delete playlist?".to_owned(),
                    body: format!(
                        "Are you sure you want to permanently delete \"{title}\"? This cannot be undone."
                    ),
                    confirm_label: "Delete".to_owned(),
                    danger: true,
                });
                Task::none()
            }

            UiMessage::RemoveFromCurrentPlaylist {
                video_id,
                set_video_id,
            } => {
                if !self.require_signed_in_toast("edit playlists") {
                    return Task::none();
                }
                let playlist_id = self
                    .ui
                    .current_page
                    .as_ref()
                    .and_then(|p| p.header.as_ref())
                    .and_then(|h| h.playlist_id.clone())
                    .or_else(|| match &self.ui.route {
                        Route::Browse { target } => {
                            Some(normalize_playlist_id(&target.id).to_owned())
                        }
                        _ => None,
                    });
                let Some(pid) = playlist_id else {
                    return Task::none();
                };
                let client = self.services.client.clone();
                Task::perform(
                    async move {
                        client
                            .remove_from_playlist(&pid, &[(video_id, set_video_id)])
                            .await
                            .map(|()| "Removed from playlist".to_owned())
                            .map_err(|e| format!("Failed to remove track: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: true,
                    },
                )
            }

            // -- Collection & Track Table --
            UiMessage::CollectionFilterChanged(filter) => {
                self.ui.collection.filter = filter;
                Task::none()
            }

            UiMessage::CollectionSortClicked(clicked) => {
                let (sort, dir) =
                    TrackSort::next_state(self.ui.collection.sort, self.ui.collection.dir, clicked);
                self.ui.collection.sort = sort;
                self.ui.collection.dir = dir;
                Task::none()
            }

            // -- Lyrics & Lyric Card --
            UiMessage::LyricsSeekToLine(idx) => {
                let start_secs = self
                    .ui
                    .lyrics
                    .lyrics
                    .as_ref()
                    .and_then(|l| l.lines.get(idx))
                    .map(|line| line.start_secs);
                if let Some(start) = start_secs {
                    let target = (start - self.ui.lyrics.offset_secs).max(0.0);
                    return self.seek_to(target);
                }
                Task::none()
            }

            UiMessage::LyricsNudgeOffset(delta) => {
                let new_offset = nudge_offset_wide(self.ui.lyrics.offset_secs, delta);
                self.apply_lyrics_offset(new_offset);
                Task::none()
            }

            UiMessage::LyricsResetOffset => {
                self.apply_lyrics_offset(0.0);
                Task::none()
            }

            UiMessage::LyricsToggleLineUp => {
                self.ui.lyrics.lining_up = !self.ui.lyrics.lining_up;
                Task::none()
            }

            UiMessage::LyricsLineUpAt(idx) => {
                let start_secs = self
                    .ui
                    .lyrics
                    .lyrics
                    .as_ref()
                    .and_then(|l| l.lines.get(idx))
                    .map(|line| line.start_secs);
                if let Some(start) = start_secs {
                    let new_offset = line_up_video_offset(start, self.ui.effective_position());
                    if let Some(lyrics) = self.ui.lyrics.lyrics.as_mut() {
                        lyrics.unsure = false;
                    }
                    self.apply_lyrics_offset(new_offset);
                    self.ui.lyrics.lining_up = false;
                    self.ui.lyrics.manual_scroll = false;
                    self.push_info_toast(format!(
                        "Lyrics lined up with the video ({new_offset:+.2}s)"
                    ));
                    return self.sync_lyrics_scroll(false);
                }
                Task::none()
            }

            UiMessage::LyricsScrolled(y) => {
                let recently_programmatic = self
                    .last_programmatic_lyric_scroll
                    .is_some_and(|at| at.elapsed() < Duration::from_millis(220));
                if !recently_programmatic && (y - self.ui.lyrics.scroll_y).abs() > 18.0 {
                    self.ui.lyrics.manual_scroll = true;
                    self.ui.lyrics.scroll_y = y.max(0.0);
                }
                Task::none()
            }

            UiMessage::LyricsReturnToActive => {
                self.ui.lyrics.manual_scroll = false;
                self.sync_lyrics_scroll(false)
            }

            UiMessage::LyricsToggleCardPicker => {
                self.ui.lyrics.card_picker_open = !self.ui.lyrics.card_picker_open;
                if self.ui.lyrics.card_picker_open {
                    if self.ui.lyrics.card_selected_lines.is_empty()
                        && let Some(lyrics) = self.ui.lyrics.lyrics.as_ref()
                    {
                        let selectable = extract_selectable_lyric_lines(lyrics);
                        if let Some(active) = self.ui.lyrics.active_line
                            && selectable.iter().any(|(i, _)| *i == active)
                        {
                            self.ui.lyrics.card_selected_lines.push(active);
                        } else if let Some((first_idx, _)) = selectable.first() {
                            self.ui.lyrics.card_selected_lines.push(*first_idx);
                        }
                    }
                } else {
                    self.ui.lyrics.card_selected_lines.clear();
                    self.ui.lyrics.card_exporting = false;
                }
                Task::none()
            }

            UiMessage::LyricsToggleCardLine(idx) => {
                if let Some(pos) = self
                    .ui
                    .lyrics
                    .card_selected_lines
                    .iter()
                    .position(|&i| i == idx)
                {
                    self.ui.lyrics.card_selected_lines.remove(pos);
                } else if self.ui.lyrics.card_selected_lines.len() < MAX_LYRIC_CARD_LINES {
                    self.ui.lyrics.card_selected_lines.push(idx);
                    self.ui.lyrics.card_selected_lines.sort_unstable();
                }
                Task::none()
            }

            UiMessage::LyricsExportCardPng => self.export_lyric_card_png(),

            // -- Sound Panel, EQ, A–B Loop & Sleep Timer --
            UiMessage::ToggleSoundPanel => {
                self.ui.sound.open = !self.ui.sound.open;
                self.sync_audio_spectrum_and_video();
                Task::none()
            }

            UiMessage::ToggleEqualiser(on) => {
                self.ui.config.sound.equaliser = on;
                self.send_sound_settings();
                self.persist_config();
                Task::none()
            }

            UiMessage::SetEqBand(band, gain) => {
                if band < self.ui.config.sound.gains.len() && gain.is_finite() {
                    self.ui.config.sound.gains[band] = gain.clamp(-12.0, 12.0);
                    self.ui.config.sound.equaliser = true;
                    self.send_sound_settings();
                }
                Task::none()
            }

            UiMessage::CommitEq => {
                self.persist_config();
                Task::none()
            }

            UiMessage::ApplyEqPreset(id) => {
                if let Some(preset) = self.ui.sound.presets.iter().find(|p| p.id == id).cloned() {
                    self.ui.config.sound.gains = preset.gains;
                    self.ui.config.sound.equaliser = true;
                    self.send_sound_settings();
                    self.persist_config();
                }
                Task::none()
            }

            UiMessage::StartSaveEqPreset => {
                self.ui.sound.saving_preset = true;
                self.ui.sound.new_preset_name.clear();
                operation::focus(widget::Id::new(SOUND_PRESET_NAME_INPUT_ID))
            }

            UiMessage::CancelSaveEqPreset => {
                self.ui.sound.saving_preset = false;
                self.ui.sound.new_preset_name.clear();
                Task::none()
            }

            UiMessage::NewEqPresetNameChanged(name) => {
                self.ui.sound.new_preset_name = name;
                Task::none()
            }

            UiMessage::ConfirmSaveEqPreset => {
                let name = self.ui.sound.new_preset_name.trim().to_owned();
                if name.is_empty() {
                    return Task::none();
                }
                let preset = EqPreset {
                    id: format!("custom-{}", chrono::Utc::now().timestamp_millis()),
                    name: name.clone(),
                    gains: self.ui.config.sound.gains,
                    custom: true,
                };
                match self.services.storage.save_custom_eq_preset(&preset) {
                    Ok(()) => {
                        self.ui.sound.presets = self
                            .services
                            .storage
                            .list_eq_presets()
                            .unwrap_or_else(|_| builtin_eq_presets());
                        self.ui.sound.saving_preset = false;
                        self.ui.sound.new_preset_name.clear();
                        self.push_info_toast(format!("Saved preset \"{name}\""));
                    }
                    Err(err) => {
                        self.push_error_toast(format!("Could not save preset: {err}"));
                    }
                }
                Task::none()
            }

            UiMessage::DeleteCustomEqPreset(id) => {
                if let Err(err) = self.services.storage.delete_custom_eq_preset(&id) {
                    self.push_error_toast(format!("Could not delete preset: {err}"));
                } else {
                    self.ui.sound.presets = self
                        .services
                        .storage
                        .list_eq_presets()
                        .unwrap_or_else(|_| builtin_eq_presets());
                }
                Task::none()
            }

            UiMessage::ToggleEvenLoudness(on) => {
                self.ui.config.sound.even_loudness = on;
                self.send_sound_settings();
                self.persist_config();
                Task::none()
            }

            UiMessage::SetSpeed(speed) => {
                if speed.is_finite() {
                    self.ui.config.sound.speed = speed.clamp(0.5, 2.0);
                    self.send_sound_settings();
                }
                Task::none()
            }

            UiMessage::CommitSpeed => {
                self.persist_config();
                Task::none()
            }

            UiMessage::ResetSpeed => {
                self.ui.config.sound.speed = 1.0;
                self.send_sound_settings();
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleKeepPitch(on) => {
                self.ui.config.sound.keep_pitch = on;
                self.send_sound_settings();
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleRatioVolume(on) => {
                self.ui.config.sound.ratio_volume = on;
                self.send_sound_settings();
                self.persist_config();
                Task::none()
            }

            UiMessage::LoopSetA => {
                let pos = self.ui.effective_position();
                self.ab_loop.set_a(pos);
                self.sync_ab_loop();
                Task::none()
            }

            UiMessage::LoopSetB => {
                let pos = self.ui.effective_position();
                self.ab_loop.set_b(pos, Instant::now());
                self.sync_ab_loop();
                Task::none()
            }

            UiMessage::LoopClear => {
                self.ab_loop.clear();
                self.sync_ab_loop();
                Task::none()
            }

            UiMessage::SleepSetMinutes(mins) => {
                self.restore_sleep_saved_volume();
                let now = Instant::now();
                self.sleep.start_minutes(u64::from(mins), now);
                self.ui.sound.sleep_label = self.sleep.format_remaining(now);
                self.ui.sound.sleep_end_of_track = false;
                self.push_info_toast(format!("Sleep timer set for {mins} min"));
                Task::none()
            }

            UiMessage::SleepSetEndOfTrack => {
                self.restore_sleep_saved_volume();
                self.sleep.start_after_track();
                self.ui.sound.sleep_label = Some("End of track".to_owned());
                self.ui.sound.sleep_end_of_track = true;
                self.push_info_toast("Playback will stop after the current track");
                Task::none()
            }

            UiMessage::SleepCancel => {
                self.restore_sleep_saved_volume();
                self.ui.sound.sleep_label = None;
                self.ui.sound.sleep_end_of_track = false;
                Task::none()
            }

            // -- Stage --
            UiMessage::StageToggleLyrics => {
                self.ui.stage.show_lyrics = !self.ui.stage.show_lyrics;
                if self.ui.stage.show_lyrics {
                    self.ui.lyrics.manual_scroll = false;
                    return self.sync_lyrics_scroll(true);
                }
                Task::none()
            }

            UiMessage::StageToggleQueueDrawer => {
                self.ui.stage.show_queue_drawer = !self.ui.stage.show_queue_drawer;
                Task::none()
            }

            UiMessage::StageToggleVideo => {
                self.ui.stage.show_video = !self.ui.stage.show_video;
                self.sync_audio_spectrum_and_video();
                if self.ui.stage.show_video && self.current_video_url.is_none() {
                    return self.reload_current_with_video();
                }
                Task::none()
            }

            UiMessage::StageToggleVinyl => {
                self.ui.stage.vinyl_mode = !self.ui.stage.vinyl_mode;
                Task::none()
            }

            UiMessage::StagePointerActivity => {
                self.stage_last_activity = Instant::now();
                self.ui.stage.resting = false;
                Task::none()
            }

            // -- Listening Stats --
            UiMessage::ListeningSetRange(range) => {
                self.ui.listening.range = range;
                self.load_listening_stats()
            }

            UiMessage::ListeningToggleIncludePodcasts(include) => {
                self.ui.listening.include_podcasts = include;
                self.load_listening_stats()
            }

            // -- Downloads & Offline Mode --
            UiMessage::DownloadTrack(item) => {
                if self.ui.config.downloads.offline_mode {
                    self.push_error_toast("Turn off Offline mode to download new tracks.");
                    return Task::none();
                }
                let Some(req) = download_track_request_from_item(&item) else {
                    self.push_error_toast("This track cannot be downloaded.");
                    return Task::none();
                };
                match self.services.downloads.enqueue_track(req) {
                    Ok(()) => self.push_info_toast(format!("Downloading \"{}\"", item.title)),
                    Err(err) => self.push_error_toast(format!("Download failed: {err}")),
                }
                Task::none()
            }

            UiMessage::DownloadCurrentCollection => self.download_current_collection(),

            UiMessage::RemoveDownloadedTrack(video_id) => {
                let dl = self.services.downloads.clone();
                Task::perform(
                    async move {
                        dl.remove_track(&video_id)
                            .await
                            .map(|()| "Removed download".to_owned())
                            .map_err(|e| format!("Failed to remove download: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: false,
                    },
                )
            }

            UiMessage::RemoveDownloadedCollection(collection_id) => {
                let title = self
                    .ui
                    .downloads
                    .collections
                    .get(&collection_id)
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| "this collection".to_owned());
                self.pending_confirm = Some(PendingConfirm::RemoveDownloadedCollection {
                    collection_id,
                    title: title.clone(),
                });
                self.ui.modal = Some(ModalKind::Confirm {
                    title: "Remove downloaded collection?".to_owned(),
                    body: format!(
                        "Remove \"{title}\" from offline downloads? Tracks used by other downloads will be kept."
                    ),
                    confirm_label: "Remove".to_owned(),
                    danger: true,
                });
                Task::none()
            }

            UiMessage::CancelDownloadTrack(video_id) => {
                self.services.downloads.cancel_track(&video_id);
                Task::none()
            }

            UiMessage::CancelDownloadCollection(collection_id) => {
                self.services.downloads.cancel_collection(&collection_id);
                Task::none()
            }

            UiMessage::CancelAllDownloads => {
                self.services.downloads.cancel_all();
                self.push_info_toast("Cancelled active downloads");
                Task::none()
            }

            UiMessage::PauseDownloads => {
                self.services.downloads.pause();
                Task::none()
            }

            UiMessage::ResumeDownloads => {
                self.services.downloads.resume();
                Task::none()
            }

            UiMessage::RetryFailedDownloads => {
                self.services.downloads.retry_failed();
                Task::none()
            }

            UiMessage::ClearFailedDownloads => {
                self.services.downloads.clear_failed();
                Task::none()
            }

            UiMessage::PlayDownloadedTrack {
                video_id,
                collection_id,
            } => self.play_downloaded_track(&video_id, collection_id.as_deref()),

            UiMessage::PlayDownloadedCollection {
                collection_id,
                shuffle,
            } => self.play_downloaded_collection(collection_id.as_deref(), shuffle),

            UiMessage::QueueDownloadedTrack {
                video_id,
                play_next,
            } => {
                // Strictly inserts into queue without hijacking active online playback
                let Some(dl_track) = self.ui.downloads.tracks.get(&video_id).cloned() else {
                    return Task::none();
                };
                let title = dl_track.title.clone();
                let track = self.track_from_downloaded(&dl_track, None);
                let qitem = QueueItem {
                    track,
                    set_video_id: None,
                    counterpart_id: None,
                    is_automix: false,
                };
                if play_next {
                    self.queue.play_next(qitem);
                    self.push_info_toast(format!("Playing \"{title}\" next"));
                } else {
                    self.queue.add_to_queue(qitem);
                    self.push_info_toast(format!("Added \"{title}\" to queue"));
                }
                self.sync_queue_to_ui();
                self.push_integration_snapshot()
            }

            UiMessage::ChooseDownloadsFolder => {
                let current_dir = self.services.downloads.directory();
                Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title("Choose Downloads Folder")
                            .set_directory(&current_dir)
                            .pick_folder()
                            .await
                            .map(|h| h.path().to_path_buf())
                    },
                    AppMessage::DownloadsDirPicked,
                )
            }

            UiMessage::OpenDownloadsFolder => {
                let dir = self.services.downloads.directory();
                let _ = std::fs::create_dir_all(&dir);
                if let Err(err) = open::that(&dir) {
                    self.push_error_toast(format!("Could not open folder: {err}"));
                }
                Task::none()
            }

            UiMessage::SetDownloadQuality(quality) => {
                self.ui.config.downloads.quality = quality;
                self.services.downloads.set_quality(quality);
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleOfflineMode(offline) => {
                self.ui.config.downloads.offline_mode = offline;
                self.services.client.set_offline(offline);
                self.persist_config();
                self.push_info_toast(if offline {
                    "Offline mode enabled"
                } else {
                    "Offline mode disabled"
                });
                if !offline && (self.ui.page_error.is_some() || self.ui.current_page.is_none()) {
                    return self.refresh_current_route(true);
                }
                Task::none()
            }

            UiMessage::TogglePreferDownloaded(prefer) => {
                self.ui.config.downloads.prefer_downloaded = prefer;
                self.persist_config();
                Task::none()
            }

            // -- Auth --
            UiMessage::OpenSignInModal => {
                self.services.detected_browsers = ytmusic_auth::detect_available_browsers();
                let browsers = self
                    .services
                    .detected_browsers
                    .iter()
                    .enumerate()
                    .map(|(idx, b)| (idx, b.label.clone()))
                    .collect();
                let interactive = ytmusic_auth::is_interactive_signin_supported();
                self.ui.modal = Some(ModalKind::SignIn {
                    cookie_input: String::new(),
                    detected_browsers: browsers,
                    webview_supported: interactive,
                    show_advanced: false,
                    busy: interactive,
                    error: None,
                });
                if interactive {
                    return self.launch_interactive_signin();
                }
                Task::none()
            }

            UiMessage::SignOut => {
                self.cancel_active_signin();
                let _ = AuthCookies::clear_keyring();
                self.services.client.set_cookie_header(None);
                let _ = self.services.storage.clear_page_cache();
                self.page_cache_mem.clear();
                self.ui.account = AccountInfo::default();
                self.ui.sidebar_library.playlists.clear();
                self.ui.sidebar_library.albums.clear();
                self.ui.sidebar_library.artists.clear();
                self.ui.sidebar_library.loading = false;
                self.ui.sidebar_library.filtering = false;
                self.ui.sidebar_library.filter.clear();
                self.ui.like_overrides.clear();
                self.push_info_toast("Signed out of YouTube Music");
                self.refresh_current_route(true)
            }

            UiMessage::SignInImportBrowser(idx) => {
                let Some(browser) = self.services.detected_browsers.get(idx).cloned() else {
                    return Task::none();
                };
                self.cancel_active_signin();
                if let Some(ModalKind::SignIn { busy, error, .. }) = self.ui.modal.as_mut() {
                    *busy = true;
                    *error = None;
                }
                let ytdlp = self.services.ytdlp_path();
                Task::perform(
                    async move {
                        ytmusic_auth::import_from_browser(&browser, ytdlp.as_deref())
                            .await
                            .map_err(|e| e.to_string())
                    },
                    AppMessage::SignInFinished,
                )
            }

            UiMessage::SignInLaunchWebview => self.launch_interactive_signin(),

            UiMessage::SignInToggleAdvanced => {
                if let Some(ModalKind::SignIn { show_advanced, .. }) = self.ui.modal.as_mut() {
                    *show_advanced = !*show_advanced;
                }
                Task::none()
            }

            UiMessage::SignInCookieChanged(val) => {
                if let Some(ModalKind::SignIn {
                    cookie_input,
                    error,
                    ..
                }) = self.ui.modal.as_mut()
                {
                    *cookie_input = val;
                    *error = None;
                }
                Task::none()
            }

            UiMessage::SignInCookieSubmit => {
                let input = match self.ui.modal.as_ref() {
                    Some(ModalKind::SignIn { cookie_input, .. }) => cookie_input.clone(),
                    _ => return Task::none(),
                };
                match AuthCookies::parse_any(&input) {
                    Ok(cookies) => Task::done(AppMessage::SignInFinished(Ok(cookies))),
                    Err(err) => {
                        if let Some(ModalKind::SignIn { error, .. }) = self.ui.modal.as_mut() {
                            *error = Some(err.to_string());
                        }
                        Task::none()
                    }
                }
            }

            UiMessage::OpenSystemBrowserSignIn => {
                if let Err(err) = ytmusic_auth::open_system_browser_signin() {
                    self.push_error_toast(err.to_string());
                }
                Task::none()
            }

            // -- Settings --
            UiMessage::SelectSettingsTab(tab) => {
                self.ui.route = Route::Settings { tab };
                self.sync_integration_health_from_lock();
                operation::scroll_to(
                    widget::Id::new(MAIN_SCROLLABLE_ID),
                    AbsoluteOffset {
                        x: Some(0.0_f32),
                        y: Some(0.0_f32),
                    },
                )
            }

            UiMessage::SetAppearanceScheme(scheme) => {
                self.ui.config.appearance.scheme = scheme;
                self.rebuild_palette();
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleColourFromArtwork(on) => {
                self.ui.config.appearance.colour_from_artwork = on;
                self.rebuild_palette();
                self.persist_config();
                Task::none()
            }

            UiMessage::SetTrayIconStyle(style) => {
                self.ui.config.appearance.tray_icon_style = style;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::SetAudioQuality(q) => {
                self.ui.config.quality.audio = q;
                self.persist_config();
                Task::none()
            }

            UiMessage::SetVideoQuality(q) => {
                self.ui.config.quality.video = q;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleContinueWhereLeftOff(on) => {
                self.ui.config.playback.continue_where_left_off = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleContinuePaused(on) => {
                self.ui.config.playback.continue_paused = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleHideToTray(on) => {
                self.ui.config.playback.hide_to_tray_on_close = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleStartOnBoot(on) => {
                match IntegrationManager::sync_autostart(on) {
                    Ok(()) => {
                        self.ui.config.playback.start_on_boot = on;
                        self.ui.integrations.autostart_enabled = on;
                        self.persist_config();
                    }
                    Err(err) => {
                        self.push_error_toast(format!("Could not update launch on boot: {err}"));
                    }
                }
                Task::none()
            }

            UiMessage::ToggleNotifyOnTrackChange(on) => {
                self.ui.config.playback.notify_on_track_change = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::ToggleShowVideoByDefault(on) => {
                self.ui.config.playback.show_video_by_default = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleMediaControls(on) => {
                self.ui.config.integrations.media_controls = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::ToggleDiscordPresence(on) => {
                self.ui.config.integrations.discord_presence = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::ToggleDiscordButtons(on) => {
                self.ui.config.integrations.discord_show_buttons = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::ToggleLastFm(on) => {
                self.ui.config.integrations.lastfm_enabled = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::LastFmApiKeyChanged(val) => {
                self.ui.config.integrations.lastfm_api_key = non_empty_trimmed(val);
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::LastFmApiSecretChanged(val) => {
                self.ui.config.integrations.lastfm_api_secret = non_empty_trimmed(val);
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::LastFmStartAuth => {
                let Some((api_key, api_secret)) =
                    ytmusic_integrations::lastfm::resolve_credentials(&self.ui.config.integrations)
                else {
                    self.ui.integrations.lastfm_err =
                        Some("Enter both a Last.fm API key and API secret first.".to_owned());
                    return Task::none();
                };
                self.ui.integrations.lastfm_err = None;
                let http = self.services.http.clone();
                Task::perform(
                    async move {
                        ytmusic_integrations::get_auth_token(&http, &api_key, &api_secret).await
                    },
                    AppMessage::LastFmTokenReady,
                )
            }

            UiMessage::LastFmFinishAuth => {
                let Some(token) = self.pending_lastfm_token.clone() else {
                    self.ui.integrations.lastfm_err =
                        Some("Start Last.fm authorization first.".to_owned());
                    return Task::none();
                };
                let Some((api_key, api_secret)) =
                    ytmusic_integrations::lastfm::resolve_credentials(&self.ui.config.integrations)
                else {
                    self.ui.integrations.lastfm_err =
                        Some("Last.fm API key and secret are required.".to_owned());
                    return Task::none();
                };
                self.ui.integrations.lastfm_err = None;
                let http = self.services.http.clone();
                Task::perform(
                    async move {
                        ytmusic_integrations::exchange_session(&http, &api_key, &api_secret, &token)
                            .await
                    },
                    AppMessage::LastFmSessionReady,
                )
            }

            UiMessage::LastFmDisconnect => {
                ytmusic_integrations::disconnect_lastfm();
                self.pending_lastfm_token = None;
                self.ui.integrations.lastfm_connected = false;
                self.ui.integrations.lastfm_auth_pending = false;
                self.ui.integrations.lastfm_err = None;
                self.ui.config.integrations.lastfm_username = None;
                self.ui.config.integrations.lastfm_enabled = false;
                self.persist_config();
                self.push_info_toast("Disconnected Last.fm");
                self.apply_integrations_config()
            }

            UiMessage::ToggleCompanionServer(on) => {
                self.ui.config.integrations.companion_server = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::ToggleCompanionAllowPairing(on) => {
                self.ui.config.integrations.companion_allow_pairing = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::CompanionPortChanged(raw) => {
                if let Ok(port) = raw.trim().parse::<u16>()
                    && port > 0
                {
                    self.ui.config.integrations.companion_port = port;
                    self.persist_config();
                    return self.apply_integrations_config();
                }
                Task::none()
            }

            UiMessage::CompanionRevokeApp(app_id) => {
                self.services.integrations.revoke_companion_app(&app_id);
                self.ui.integrations.companion_apps = self
                    .services
                    .integrations
                    .authorized_companion_apps()
                    .into_iter()
                    .map(|a| (a.app_id, a.app_name, a.app_version))
                    .collect();
                self.push_info_toast("Revoked remote app access");
                Task::none()
            }

            UiMessage::CompanionRespondPairing { code, allow } => {
                if matches!(self.ui.modal, Some(ModalKind::CompanionPairing { .. })) {
                    self.ui.modal = None;
                }
                let decision = if allow {
                    PairingDecision::Allow
                } else {
                    PairingDecision::Deny
                };
                self.services
                    .integrations
                    .respond_companion_pairing(&code, decision);
                self.ui.integrations.companion_apps = self
                    .services
                    .integrations
                    .authorized_companion_apps()
                    .into_iter()
                    .map(|a| (a.app_id, a.app_name, a.app_version))
                    .collect();
                self.push_info_toast(if allow {
                    "Remote app paired"
                } else {
                    "Pairing request denied"
                });
                Task::none()
            }

            UiMessage::StartRecordHotkey(slot) => {
                self.ui.integrations.recording_hotkey = Some(slot);
                Task::none()
            }

            UiMessage::ClearHotkey(slot) => {
                if self.ui.integrations.recording_hotkey == Some(slot) {
                    self.ui.integrations.recording_hotkey = None;
                }
                set_hotkey_slot(&mut self.ui.config.hotkeys, slot, None);
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::ToggleCheckUpdates(on) => {
                self.ui.config.integrations.check_for_updates = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::CheckForUpdatesNow => {
                if self.ui.config.downloads.offline_mode {
                    self.ui.integrations.update_status =
                        Some("Turn off Offline mode to check for updates.".to_owned());
                    return Task::none();
                }
                self.ui.integrations.update_checking = true;
                self.ui.integrations.update_status = None;
                let http = self.services.http.clone();
                Task::perform(
                    async move {
                        ytmusic_integrations::check_for_updates(&http, env!("CARGO_PKG_VERSION"))
                            .await
                    },
                    AppMessage::UpdateCheckFinished,
                )
            }

            // -- Overlays, Context Menu, Modals, Palette, Toasts --
            UiMessage::OpenItemContextMenu {
                item,
                anchor_x,
                anchor_y,
            } => {
                let (ax, ay) = if anchor_x <= 0.5 && anchor_y <= 0.5 {
                    (
                        (self.ui.viewport_w * 0.5 - 128.0).max(16.0),
                        (self.ui.viewport_h * 0.30).max(72.0),
                    )
                } else {
                    (anchor_x, anchor_y)
                };
                self.ui.context_menu = Some(ContextMenuState {
                    title: Some(item.title.clone()),
                    item: Some(item),
                    queue_index: None,
                    collection_browse_id: None,
                    anchor_x: ax,
                    anchor_y: ay,
                });
                Task::none()
            }

            UiMessage::OpenQueueContextMenu {
                index,
                anchor_x,
                anchor_y,
            } => {
                let (ax, ay) = if anchor_x <= 0.5 && anchor_y <= 0.5 {
                    (
                        (self.ui.viewport_w - 300.0).max(16.0),
                        (self.ui.viewport_h * 0.32).max(72.0),
                    )
                } else {
                    (anchor_x, anchor_y)
                };
                let title = self
                    .ui
                    .player
                    .queue
                    .get(index)
                    .map(|q| q.track.title.clone());
                self.ui.context_menu = Some(ContextMenuState {
                    title,
                    item: None,
                    queue_index: Some(index),
                    collection_browse_id: None,
                    anchor_x: ax,
                    anchor_y: ay,
                });
                Task::none()
            }

            UiMessage::CloseContextMenu => {
                self.ui.context_menu = None;
                Task::none()
            }

            UiMessage::CloseModal => {
                self.cancel_active_signin();
                self.ui.modal = None;
                self.pending_confirm = None;
                Task::none()
            }

            UiMessage::ConfirmModal => self.handle_confirm_modal(),

            UiMessage::ModalPlaylistTitleChanged(val) => {
                if let Some(
                    ModalKind::CreatePlaylist { title, error, .. }
                    | ModalKind::RenamePlaylist { title, error, .. },
                ) = self.ui.modal.as_mut()
                {
                    *title = val;
                    *error = None;
                }
                Task::none()
            }

            UiMessage::ModalPlaylistDescriptionChanged(val) => {
                if let Some(
                    ModalKind::CreatePlaylist {
                        description, error, ..
                    }
                    | ModalKind::RenamePlaylist {
                        description, error, ..
                    },
                ) = self.ui.modal.as_mut()
                {
                    *description = val;
                    *error = None;
                }
                Task::none()
            }

            UiMessage::ModalPlaylistSubmit => self.handle_modal_playlist_submit(),

            UiMessage::ModalPlaylistFilterChanged(val) => {
                if let Some(ModalKind::AddToPlaylist { filter, .. }) = self.ui.modal.as_mut() {
                    *filter = val;
                }
                Task::none()
            }

            UiMessage::ModalToggleTrackInPlaylist {
                playlist_id,
                video_id,
                currently_contains,
            } => self.handle_modal_toggle_track_in_playlist(
                playlist_id,
                video_id,
                currently_contains,
            ),

            UiMessage::OpenCommandPalette => {
                self.ui.command_palette_open = true;
                self.ui.command_palette_query.clear();
                let (cmds, _) = filtered_palette_commands(&self.ui);
                self.ui.command_palette_selected_id = cmds.first().map(|c| c.id.clone());
                operation::focus(widget::Id::new(COMMAND_PALETTE_INPUT_ID))
            }

            UiMessage::CloseCommandPalette => {
                self.ui.command_palette_open = false;
                self.ui.command_palette_query.clear();
                Task::none()
            }

            UiMessage::CommandPaletteQueryChanged(q) => {
                self.ui.command_palette_query = q;
                let (cmds, _) = filtered_palette_commands(&self.ui);
                let still_present = self
                    .ui
                    .command_palette_selected_id
                    .as_deref()
                    .is_some_and(|sel| cmds.iter().any(|c| c.id == sel));
                if !still_present {
                    self.ui.command_palette_selected_id = cmds.first().map(|c| c.id.clone());
                }
                Task::none()
            }

            UiMessage::CommandPaletteSelect(cmd_id) => {
                let (cmds, _) = filtered_palette_commands(&self.ui);
                let action = cmds.into_iter().find(|c| c.id == cmd_id).map(|c| c.action);
                self.ui.command_palette_open = false;
                self.ui.command_palette_query.clear();
                if let Some(act) = action {
                    return self.handle_ui(act);
                }
                Task::none()
            }

            UiMessage::ToggleShortcutSheet => {
                self.ui.shortcut_sheet_open = !self.ui.shortcut_sheet_open;
                Task::none()
            }

            UiMessage::DismissToast(id) => {
                self.remove_toast(id);
                Task::none()
            }

            UiMessage::ToastAction(id) => {
                let action = self.toast_actions.remove(&id);
                self.remove_toast(id);
                match action {
                    Some(ToastActionKind::Navigate(route)) => self.navigate_to(route, true),
                    Some(ToastActionKind::OpenSignIn) => self.handle_ui(UiMessage::OpenSignInModal),
                    None => Task::none(),
                }
            }

            UiMessage::CopyText(text) => {
                self.push_info_toast("Copied to clipboard");
                clipboard::write(text)
            }

            UiMessage::Noop => Task::none(),
        }
    }

    // -----------------------------------------------------------------------
    // Window Lifecycle, Keyboard Shortcuts, Animation & Periodic Ticks
    // -----------------------------------------------------------------------

    fn handle_window_opened(&mut self, id: window::Id) -> Task<AppMessage> {
        if self.verify_dir.is_some() {
            if Some(id) == self.main_window && !self.verify_started {
                self.verify_started = true;
                return schedule_verify_step(0, 350);
            }
            if Some(id) == self.mini_window {
                return schedule_verify_step(7, 350);
            }
        }
        Task::none()
    }

    fn handle_window_close_requested(&mut self, id: window::Id) -> Task<AppMessage> {
        if Some(id) == self.mini_window {
            self.mini_window = None;
            self.ui.miniplayer_open = false;
            return window::close(id);
        }

        if Some(id) == self.main_window {
            if self.ui.config.playback.hide_to_tray_on_close
                && self.ui.integrations.tray_err.is_none()
                && self.verify_dir.is_none()
                && !self.closing_app
            {
                self.persist_config();
                return window::minimize(id, true);
            }
            return self.begin_shutdown();
        }

        window::close(id)
    }

    fn begin_shutdown(&mut self) -> Task<AppMessage> {
        self.closing_app = true;
        self.flush_pending_play_record();
        self.persist_config();
        self.services.audio.send(AudioCommand::Stop);

        let mut tasks = Vec::new();
        if let Some(mini_id) = self.mini_window.take() {
            self.ui.miniplayer_open = false;
            tasks.push(window::close(mini_id));
        }

        self.cancel_active_signin();
        self.services.integrations.shutdown();
        tasks.push(iced::exit());
        batch_tasks(tasks)
    }

    fn handle_key_pressed(&mut self, key: Key, modifiers: Modifiers) -> Task<AppMessage> {
        // 1. Hotkey recorder captures next pressed key combination
        if let Some(slot) = self.ui.integrations.recording_hotkey {
            if matches!(key, Key::Named(Named::Escape)) {
                self.ui.integrations.recording_hotkey = None;
                return Task::none();
            }
            if let Some(binding) = format_keybind(&key, modifiers) {
                set_hotkey_slot(&mut self.ui.config.hotkeys, slot, Some(binding.clone()));
                self.ui.integrations.recording_hotkey = None;
                self.persist_config();
                self.push_info_toast(format!("Set {} to {binding}", slot.label()));
                return self.apply_integrations_config();
            }
            return Task::none();
        }

        // 2. Escape closes topmost active overlay layer
        if matches!(key, Key::Named(Named::Escape)) {
            if self.ui.context_menu.is_some() {
                self.ui.context_menu = None;
            } else if self.ui.command_palette_open {
                self.ui.command_palette_open = false;
                self.ui.command_palette_query.clear();
            } else if self.ui.shortcut_sheet_open {
                self.ui.shortcut_sheet_open = false;
            } else if self.ui.modal.is_some() {
                self.cancel_active_signin();
                self.ui.modal = None;
                self.pending_confirm = None;
            } else if self.ui.sound.open {
                self.ui.sound.open = false;
                self.sync_audio_spectrum_and_video();
            } else if self.ui.lyrics.card_picker_open {
                self.ui.lyrics.card_picker_open = false;
                self.ui.lyrics.card_selected_lines.clear();
                self.ui.lyrics.card_exporting = false;
            } else if self.ui.volume_popover_open {
                self.ui.volume_popover_open = false;
            } else if self.ui.search.focused {
                self.ui.search.focused = false;
            } else if self.ui.stage.open {
                self.ui.stage.open = false;
                self.sync_audio_spectrum_and_video();
            }
            return Task::none();
        }

        // 3. Ctrl/Cmd + K or Ctrl/Cmd + P toggles Command Palette
        if modifiers.command() && matches!(key.as_ref(), Key::Character("k" | "K" | "p" | "P")) {
            if self.ui.command_palette_open {
                return self.handle_ui(UiMessage::CloseCommandPalette);
            } else {
                return self.handle_ui(UiMessage::OpenCommandPalette);
            }
        }

        // 4. Ctrl/Cmd + F focuses SearchBox (when not in fullscreen Stage)
        if modifiers.command() && matches!(key.as_ref(), Key::Character("f" | "F")) {
            if !self.ui.stage.open {
                self.ui.search.focused = true;
                return operation::focus(widget::Id::new(SEARCH_INPUT_ID));
            }
            return Task::none();
        }

        // 5. Ignore single-key shortcuts when a modal/palette/input overlay is active
        let overlay_input_active = self.ui.modal.is_some()
            || self.ui.command_palette_open
            || self.ui.shortcut_sheet_open
            || self.ui.lyrics.card_picker_open
            || self.ui.sound.saving_preset
            || self.ui.search.focused;
        if overlay_input_active || modifiers.control() || modifiers.alt() || modifiers.logo() {
            return Task::none();
        }

        match key.as_ref() {
            Key::Character("/") => {
                if !self.ui.stage.open {
                    self.ui.search.focused = true;
                    return operation::focus(widget::Id::new(SEARCH_INPUT_ID));
                }
                Task::none()
            }
            Key::Named(Named::Space) | Key::Character(" ") => {
                self.handle_ui(UiMessage::TogglePlayPause)
            }
            Key::Character("n" | "N") if modifiers.shift() => self.handle_ui(UiMessage::NextTrack),
            Key::Character("p" | "P") if modifiers.shift() => {
                self.handle_ui(UiMessage::PreviousTrack)
            }
            Key::Character("m" | "M") if !modifiers.shift() => {
                self.handle_ui(UiMessage::ToggleMute)
            }
            Key::Character("l" | "L") if !modifiers.shift() => {
                self.handle_ui(UiMessage::ToggleLikeCurrent)
            }
            Key::Character("f" | "F") if !modifiers.shift() => {
                self.handle_ui(UiMessage::OpenStage(!self.ui.stage.open))
            }
            Key::Character("s" | "S") if !modifiers.shift() => {
                self.handle_ui(UiMessage::ToggleShuffle)
            }
            Key::Character("r" | "R") if !modifiers.shift() => {
                self.handle_ui(UiMessage::CycleRepeat)
            }
            Key::Character("e" | "E") if !modifiers.shift() => {
                self.handle_ui(UiMessage::ToggleSoundPanel)
            }
            Key::Character("q" | "Q") if !modifiers.shift() => {
                if self.ui.stage.open {
                    self.handle_ui(UiMessage::StageToggleQueueDrawer)
                } else {
                    self.handle_ui(UiMessage::SelectPanelTab(PanelTab::Queue))
                }
            }
            Key::Character("?") => self.handle_ui(UiMessage::ToggleShortcutSheet),
            Key::Named(Named::ArrowRight) => {
                let target = (self.ui.effective_position() + 5.0).min(self.ui.player.duration_secs);
                self.seek_to(target)
            }
            Key::Named(Named::ArrowLeft) => {
                let target = (self.ui.effective_position() - 5.0).max(0.0);
                self.seek_to(target)
            }
            Key::Named(Named::ArrowUp) => {
                let vol = (self.ui.player.volume + 0.05).clamp(0.0, 1.0);
                let _ = self.handle_ui(UiMessage::SetVolume(vol));
                self.handle_ui(UiMessage::CommitVolume)
            }
            Key::Named(Named::ArrowDown) => {
                let vol = (self.ui.player.volume - 0.05).clamp(0.0, 1.0);
                let _ = self.handle_ui(UiMessage::SetVolume(vol));
                self.handle_ui(UiMessage::CommitVolume)
            }
            _ => Task::none(),
        }
    }

    fn handle_animation_tick(&mut self, now: Instant) -> Task<AppMessage> {
        let dt = self
            .last_anim_instant
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32().min(0.1))
            .unwrap_or(1.0 / 60.0);
        self.last_anim_instant = Some(now);

        self.ui.anim_time += dt;
        if self.ui.anim_time > 100_000.0 {
            self.ui.anim_time -= 100_000.0;
        }

        if self.ui.stage.glow_blend < 1.0 {
            self.ui.stage.glow_blend =
                (self.ui.stage.glow_blend + dt / GLOW_CROSSFADE_SECS).min(1.0);
        }

        if self.ui.page_ambient_blend < 1.0 {
            self.ui.page_ambient_blend = (self.ui.page_ambient_blend + dt / 0.65_f32).min(1.0);
            if self.ui.page_ambient_blend >= 1.0 {
                self.ui.prev_page_ambient_url = None;
            }
        }

        if self.ui.room_ambient_blend < 1.0 {
            self.ui.room_ambient_blend = (self.ui.room_ambient_blend + dt / 0.85_f32).min(1.0);
            if self.ui.room_ambient_blend >= 1.0 {
                self.ui.prev_room_ambient_url = None;
            }
        }

        if self.seed_blend < 1.0 {
            self.seed_blend = (self.seed_blend + dt / 0.45_f32).min(1.0);
            let ease = 1.0 - (1.0 - self.seed_blend).powi(3);
            self.display_seed = Seed::lerp(self.prev_seed, self.target_seed, ease);
            self.ui.palette = Palette::from_scheme(
                self.display_seed,
                self.ui.config.appearance.scheme,
                self.ui.system_dark,
                self.ui.config.appearance.colour_from_artwork,
            );
        }

        if self.ui.is_playing() && self.ui.stage.open {
            // Smooth 33.3 RPM vinyl rotation (~0.555 rev/sec -> ~3.49 rad/sec, slightly gentle ~1.25 rad/sec)
            self.ui.stage.vinyl_angle_rad =
                (self.ui.stage.vinyl_angle_rad + dt * 1.25) % std::f32::consts::TAU;
        }

        if self.ui.stage.open && self.verify_dir.is_none() {
            let idle = now.saturating_duration_since(self.stage_last_activity) > STAGE_IDLE_TIMEOUT;
            self.ui.stage.resting = idle;
        }

        // Smoothly glide synced lyrics toward the active line in both Side Panel and Stage
        if self.verify_dir.is_none()
            && !self.ui.lyrics.manual_scroll
            && !self.ui.lyrics.card_picker_open
            && !self.ui.lyrics.lining_up
            && let Some((scroll_id, _)) = self.visible_lyrics_scroller()
        {
            let diff = self.lyrics_scroll_target_y - self.ui.lyrics.scroll_y;
            if diff.abs() > 0.5 {
                let alpha = 1.0 - (-8.5_f32 * dt).exp();
                let next_y = if diff.abs() < 1.0 {
                    self.lyrics_scroll_target_y
                } else {
                    (self.ui.lyrics.scroll_y + diff * alpha).max(0.0)
                };
                self.ui.lyrics.scroll_y = next_y;
                self.last_programmatic_lyric_scroll = Some(now);
                return operation::scroll_to(
                    widget::Id::new(scroll_id),
                    AbsoluteOffset {
                        x: None,
                        y: Some(next_y),
                    },
                );
            }
        }

        Task::none()
    }

    fn handle_periodic_tick(&mut self, now: Instant) -> Task<AppMessage> {
        // 1. Auto-dismiss expired toasts
        let expired: Vec<u64> = self
            .toast_deadlines
            .iter()
            .filter_map(|(&id, &deadline)| (now >= deadline).then_some(id))
            .collect();
        for id in expired {
            self.remove_toast(id);
        }

        // 2. Flush debounced window resize config writes
        if self.config_dirty {
            self.config_dirty = false;
            self.persist_config();
        }

        // 3. Sleep timer tick (strictly preserves mute when fade_volume is None)
        if self.sleep.is_active() {
            match self
                .sleep
                .tick(now, self.ui.player.volume, self.ui.player.muted)
            {
                SleepTick::Inactive => {
                    self.ui.sound.sleep_label = self.sleep.format_remaining(now);
                }
                SleepTick::Remaining { fade_volume, .. } => {
                    self.ui.sound.sleep_label = self.sleep.format_remaining(now);
                    if let Some(vol) = fade_volume
                        && !self.ui.player.muted
                    {
                        self.ui.player.volume = vol;
                        self.services.audio.send(AudioCommand::SetVolume(vol));
                    }
                }
                SleepTick::Expired => {
                    self.ui.sound.sleep_label = None;
                    self.ui.sound.sleep_end_of_track = false;
                    self.services.audio.send(AudioCommand::Pause);
                    self.ui.player.state = PlaybackState::Paused;
                    if let Some(saved) = self.sleep.take_saved_volume()
                        && !self.ui.player.muted
                    {
                        self.ui.player.volume = saved;
                        self.services.audio.send(AudioCommand::SetVolume(saved));
                    }
                    self.push_info_toast("Sleep timer finished — playback paused.");
                    return self.push_integration_snapshot();
                }
            }
        }

        Task::none()
    }

    // -----------------------------------------------------------------------
    // Navigation, Page Fetching & Image Queueing
    // -----------------------------------------------------------------------

    fn navigate_to(&mut self, route: Route, push_history: bool) -> Task<AppMessage> {
        if push_history && self.ui.route != route {
            self.history_back.push(self.ui.route.clone());
            if self.history_back.len() > MAX_HISTORY_LEN {
                self.history_back.remove(0);
            }
            self.history_fwd.clear();
        }
        self.ui.can_go_back = !self.history_back.is_empty();
        self.ui.can_go_forward = !self.history_fwd.is_empty();

        self.ui.route = route.clone();
        self.ui.collection.filter.clear();
        self.ui.collection.sort = TrackSort::Default;
        self.ui.collection.dir = SortDir::Asc;
        self.ui.collection.loading_more = false;
        self.ui.context_menu = None;
        self.ui.search.focused = false;

        if !matches!(route, Route::Browse { .. }) {
            self.ui.page_seed = Seed::DEFAULT;
            if !matches!(
                route,
                Route::Home
                    | Route::Explore
                    | Route::NewReleases
                    | Route::Charts
                    | Route::Moods
                    | Route::History
                    | Route::Listening
                    | Route::Downloads {
                        collection_id: Some(_)
                    }
            ) {
                self.set_page_ambient_url(None);
            }
            self.rebuild_palette();
        }

        if let Route::Search { ref query, .. } = route {
            self.ui.search.input = query.clone();
        }

        let mut tasks = vec![operation::scroll_to(
            widget::Id::new(MAIN_SCROLLABLE_ID),
            AbsoluteOffset {
                x: Some(0.0_f32),
                y: Some(0.0_f32),
            },
        )];

        match &route {
            Route::Listening => {
                self.ui.page_loading = false;
                self.ui.page_error = None;
                tasks.push(self.load_listening_stats());
            }
            Route::Downloads { .. } => {
                self.ui.page_loading = false;
                self.ui.page_error = None;
                self.populate_local_download_covers();
            }
            Route::Settings { .. } => {
                self.ui.page_loading = false;
                self.ui.page_error = None;
                self.sync_integration_health_from_lock();
            }
            _ => {
                tasks.push(self.fetch_route_page(route, false));
            }
        }

        batch_tasks(tasks)
    }

    fn refresh_current_route(&mut self, force_refresh: bool) -> Task<AppMessage> {
        match &self.ui.route {
            Route::Listening => self.load_listening_stats(),
            Route::Downloads { .. } => {
                self.ui.downloads = self.services.downloads.snapshot();
                self.populate_local_download_covers();
                Task::none()
            }
            Route::Settings { .. } => {
                self.sync_integration_health_from_lock();
                Task::none()
            }
            route => self.fetch_route_page(route.clone(), force_refresh),
        }
    }

    fn fetch_route_page(&mut self, route: Route, force_refresh: bool) -> Task<AppMessage> {
        self.page_gen = self.page_gen.wrapping_add(1).max(1);
        let generation = self.page_gen;
        self.ui.page_error = None;

        // Synchronous in-memory / SQLite cache lookup eliminates 100% of skeleton flashes
        // when switching between previously visited albums, playlists, and tabs.
        if !force_refresh && let Some(key) = services::route_cache_key(&route) {
            let cached_page = self.page_cache_mem.get(&key).cloned().or_else(|| {
                let now_ms = chrono::Utc::now().timestamp_millis();
                match self.services.storage.get_cached_page(&key) {
                    Ok(Some((page, saved_at)))
                        if self.services.client.is_offline()
                            || now_ms.saturating_sub(saved_at) < 3 * 60 * 1000 =>
                    {
                        Some(page)
                    }
                    _ => None,
                }
            });
            if let Some(page) = cached_page {
                self.ui.page_loading = false;
                return self.handle_page_loaded(generation, route, Ok(page));
            }
        }

        self.ui.page_loading = true;
        if !force_refresh {
            self.ui.current_page = None;
        }
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let route_clone = route.clone();
        Task::perform(
            services::fetch_page_for_route(client, storage, route_clone, force_refresh),
            move |result| AppMessage::PageLoaded {
                generation,
                route,
                result,
            },
        )
    }

    fn load_more_current_page(&mut self) -> Task<AppMessage> {
        if self.ui.collection.loading_more {
            return Task::none();
        }
        let token = self.ui.current_page.as_ref().and_then(|page| {
            page.continuation.clone().or_else(|| {
                page.sections
                    .iter()
                    .rev()
                    .find_map(|s| s.continuation.clone())
            })
        });
        let Some(token) = token else {
            return Task::none();
        };
        self.ui.collection.loading_more = true;
        let generation = self.page_gen;
        let client = self.services.client.clone();
        let route = self.ui.route.clone();
        Task::perform(
            services::fetch_continuation_page(client, route, token),
            move |result| AppMessage::MoreLoaded { generation, result },
        )
    }

    fn handle_page_loaded(
        &mut self,
        generation: u64,
        route: Route,
        result: Result<Page, String>,
    ) -> Task<AppMessage> {
        if generation != self.page_gen {
            return Task::none();
        }
        self.ui.page_loading = false;
        match result {
            Ok(page) => {
                self.ui.page_error = None;
                if let Some(key) = services::route_cache_key(&route) {
                    if self.page_cache_mem.len() >= 32
                        && !self.page_cache_mem.contains_key(&key)
                        && let Some(evict) = self.page_cache_mem.keys().next().cloned()
                    {
                        self.page_cache_mem.remove(&evict);
                    }
                    self.page_cache_mem.insert(key, page.clone());
                }
                let mut tasks = Vec::new();
                let is_browse = matches!(route, Route::Browse { .. });
                self.enqueue_page_images(&page, is_browse, &mut tasks);

                // Light Home / Explore / Charts / Moods / History top 640px wash from
                // the page's leading artwork (matching Electron BrowseView.vue `:light`).
                if !is_browse
                    && page.header.is_none()
                    && matches!(
                        route,
                        Route::Home
                            | Route::Explore
                            | Route::NewReleases
                            | Route::Charts
                            | Route::Moods
                            | Route::History
                    )
                    && let Some(light_url) = page
                        .sections
                        .iter()
                        .flat_map(|s| s.items.iter())
                        .take(6)
                        .find_map(|item| best_thumbnail(&item.thumbs, 320).map(str::to_owned))
                {
                    self.enqueue_image_fetch(light_url, false, true, &mut tasks);
                }

                // Keep sidebar library browser synced whenever Library tabs load.
                if let Route::Library { tab } = route {
                    match tab {
                        ytmusic_core::LibraryTab::Playlists => {
                            self.apply_sidebar_library_page(
                                SidebarLibraryTab::Playlists,
                                &page,
                                &mut tasks,
                            );
                        }
                        ytmusic_core::LibraryTab::Albums => {
                            self.apply_sidebar_library_page(
                                SidebarLibraryTab::Albums,
                                &page,
                                &mut tasks,
                            );
                        }
                        ytmusic_core::LibraryTab::Artists => {
                            self.apply_sidebar_library_page(
                                SidebarLibraryTab::Artists,
                                &page,
                                &mut tasks,
                            );
                        }
                        _ => {}
                    }
                }

                self.ui.current_page = Some(page);
                batch_tasks(tasks)
            }
            Err(err) => {
                self.ui.page_error = Some(err);
                Task::none()
            }
        }
    }

    fn handle_more_loaded(
        &mut self,
        generation: u64,
        result: Result<Page, String>,
    ) -> Task<AppMessage> {
        if generation != self.page_gen {
            return Task::none();
        }
        self.ui.collection.loading_more = false;
        match result {
            Ok(more) => {
                let mut tasks = Vec::new();
                self.enqueue_page_images(&more, false, &mut tasks);
                if let Some(page) = self.ui.current_page.as_mut() {
                    for sec in more.sections {
                        if sec.title.is_none()
                            && let Some(last) = page.sections.last_mut()
                            && last.layout == sec.layout
                        {
                            last.items.extend(sec.items);
                            last.continuation = sec.continuation;
                        } else {
                            page.sections.push(sec);
                        }
                    }
                    page.continuation = more.continuation;
                }
                batch_tasks(tasks)
            }
            Err(err) => {
                self.push_error_toast(format!("Could not load more items: {err}"));
                Task::none()
            }
        }
    }

    fn load_listening_stats(&mut self) -> Task<AppMessage> {
        self.ui.listening.loading = true;
        let storage = self.services.storage.clone();
        let range = self.ui.listening.range;
        let include_podcasts = self.ui.listening.include_podcasts;
        let now_ms = chrono::Utc::now().timestamp_millis();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    storage
                        .listening_summary(range, include_podcasts, now_ms)
                        .unwrap_or_default()
                })
                .await
                .unwrap_or_default()
            },
            move |summary| AppMessage::ListeningLoaded {
                range,
                include_podcasts,
                summary,
            },
        )
    }

    fn enqueue_image_fetch(
        &mut self,
        url: String,
        is_track_cover: bool,
        is_page_cover: bool,
        tasks: &mut Vec<Task<AppMessage>>,
    ) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        let url = trimmed.to_owned();

        // Reuse cached bytes immediately for seed & ambient extraction when switching tracks/pages.
        // A cover that a card or a row has already loaded lights its page just the same.
        let gives_light = is_track_cover || is_page_cover;
        let cached_bytes = self.artwork_bytes_cache.get(&url).cloned().or_else(|| {
            match self.ui.images.get(&url) {
                Some(iced_image::Handle::Bytes(_, bytes)) if gives_light => Some(bytes.to_vec()),
                _ => None,
            }
        });
        if let Some(cached_bytes) = cached_bytes {
            if (is_track_cover || is_page_cover) && !self.ui.images.has_ambient(&url) {
                self.ui
                    .images
                    .insert_ambient_from_bytes(&url, &cached_bytes);
            }
            if is_track_cover {
                self.set_room_ambient_url(Some(url.clone()));
                self.apply_track_flow_grid(&url);
            }
            if is_page_cover {
                self.set_page_ambient_url(Some(url.clone()));
            }
            if let Some(seed) = seed_from_image_bytes(&cached_bytes) {
                if is_track_cover {
                    self.apply_track_seed(seed);
                }
                if is_page_cover && matches!(self.ui.route, Route::Browse { .. }) {
                    self.ui.page_seed = seed;
                    self.rebuild_palette();
                }
            }
        }

        let is_remote = url.starts_with("http://") || url.starts_with("https://");
        if !is_remote && (is_track_cover || is_page_cover) {
            let local_path = Path::new(&url);
            if local_path.is_file() {
                if !self.ui.images.has_ambient(&url) {
                    self.ui.images.insert_ambient_from_path(&url, local_path);
                }
                if is_track_cover {
                    self.set_room_ambient_url(Some(url.clone()));
                    self.apply_track_flow_grid(&url);
                }
                if is_page_cover {
                    self.set_page_ambient_url(Some(url.clone()));
                }
                if let Ok(bytes) = std::fs::read(local_path)
                    && let Some(seed) = seed_from_image_bytes(&bytes)
                {
                    if is_track_cover {
                        self.apply_track_seed(seed);
                    }
                    if is_page_cover {
                        self.ui.page_seed = seed;
                        self.rebuild_palette();
                    }
                }
            }
        }

        if self.ui.images.has_or_pending(&url) {
            if gives_light && self.ui.images.get(&url).is_none() {
                let awaited = self.awaited_covers.entry(url).or_default();
                awaited.for_track |= is_track_cover;
                if is_page_cover {
                    awaited.for_page = Some(self.page_gen);
                }
            }
            return;
        }

        if is_remote && self.ui.config.downloads.offline_mode {
            return;
        }

        self.ui.images.mark_pending(url.clone());
        let http = self.services.http.clone();
        let page_gen = self.page_gen;
        tasks.push(Task::perform(
            services::fetch_image_bytes(http, url.clone()),
            move |bytes| AppMessage::ImageFetched {
                url,
                bytes,
                is_track_cover,
                is_page_cover,
                page_gen,
            },
        ));
    }

    fn enqueue_page_images(
        &mut self,
        page: &Page,
        extract_page_seed: bool,
        tasks: &mut Vec<Task<AppMessage>>,
    ) {
        if let Some(header) = page.header.as_ref() {
            let hero_min = if header.kind == ItemKind::Artist {
                1200
            } else {
                400
            };
            let primary_url = best_thumbnail(&header.thumbs, hero_min).map(str::to_owned);
            if let Some(url) = primary_url.clone() {
                self.enqueue_image_fetch(url, false, extract_page_seed, tasks);
            }
            if let Some(url) = best_thumbnail(&header.thumbs, 400)
                && primary_url.as_deref() != Some(url)
            {
                self.enqueue_image_fetch(url.to_owned(), false, false, tasks);
            }
            if let Some(url) = best_thumbnail(&header.by_thumbs, 180) {
                self.enqueue_image_fetch(url.to_owned(), false, false, tasks);
            }
            if let Some(url) = best_thumbnail(&header.by_thumbs, 64) {
                self.enqueue_image_fetch(url.to_owned(), false, false, tasks);
            }
        }

        for section in &page.sections {
            let min_size = match section.layout {
                SectionLayout::Tracks => 120,
                SectionLayout::Feature => 320,
                SectionLayout::Cards | SectionLayout::Grid | SectionLayout::Moods => 200,
                SectionLayout::Message => continue,
            };
            for item in &section.items {
                if let Some(url) = best_thumbnail(&item.thumbs, min_size) {
                    self.enqueue_image_fetch(url.to_owned(), false, false, tasks);
                }
                if min_size != 320
                    && matches!(section.layout, SectionLayout::Cards | SectionLayout::Grid)
                    && let Some(url) = best_thumbnail(&item.thumbs, 320)
                {
                    self.enqueue_image_fetch(url.to_owned(), false, false, tasks);
                }
            }
        }
    }

    fn enqueue_pin_images(&mut self, tasks: &mut Vec<Task<AppMessage>>) {
        let urls: Vec<String> = self
            .ui
            .pins
            .iter()
            .filter_map(|p| p.thumb.clone())
            .collect();
        for url in urls {
            self.enqueue_image_fetch(url, false, false, tasks);
        }
    }

    fn enqueue_track_cover_and_queue_images(&mut self, tasks: &mut Vec<Task<AppMessage>>) {
        if let Some(track) = self.ui.player.track.clone() {
            if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty()) {
                self.enqueue_image_fetch(local.to_owned(), true, false, tasks);
            }
            if let Some(url) = best_thumbnail(&track.thumbnails, 600) {
                self.enqueue_image_fetch(url.to_owned(), true, false, tasks);
            } else if let Some(url) = best_thumbnail(&track.thumbnails, 320) {
                self.enqueue_image_fetch(url.to_owned(), true, false, tasks);
            }
        }

        let queue_urls: Vec<String> = self
            .ui
            .player
            .queue
            .iter()
            .take(40)
            .filter_map(|q| {
                q.track
                    .local_cover_path
                    .clone()
                    .or_else(|| best_thumbnail(&q.track.thumbnails, 120).map(str::to_owned))
            })
            .collect();
        for url in queue_urls {
            self.enqueue_image_fetch(url, false, false, tasks);
        }
    }

    fn handle_image_fetched(
        &mut self,
        url: String,
        bytes: Option<Vec<u8>>,
        is_track_cover: bool,
        is_page_cover: bool,
        page_gen: u64,
    ) {
        let awaited = self.awaited_covers.remove(&url).unwrap_or_default();
        let is_track_cover = is_track_cover || awaited.for_track;
        let is_page_cover = is_page_cover || awaited.for_page.is_some();
        let page_gen = awaited.for_page.unwrap_or(page_gen);

        let Some(bytes) = bytes else {
            self.ui.images.mark_failed(url);
            return;
        };

        let handle = iced_image::Handle::from_bytes(bytes.clone());
        self.ui.images.insert(url.clone(), handle.clone());

        // Alias the high-res track cover handle across all thumbnail URLs of the active track
        // so PlayerDock (160px), LyricCard (240px), Miniplayer (320px), and Stage (600px) all hit cache.
        let matches_current_track = self.ui.player.track.as_ref().is_some_and(|t| {
            t.local_cover_path.as_deref() == Some(url.as_str())
                || t.thumbnails.iter().any(|th| th.url == url)
        });
        if matches_current_track && let Some(track) = self.ui.player.track.as_ref() {
            for thumb in &track.thumbnails {
                if !thumb.url.is_empty() && thumb.url != url {
                    self.ui.images.insert(thumb.url.clone(), handle.clone());
                }
            }
        }

        if is_track_cover || is_page_cover {
            if self.artwork_bytes_cache.len() >= MAX_ARTWORK_BYTES_CACHE
                && let Some(evict) = self.artwork_bytes_cache.keys().next().cloned()
            {
                self.artwork_bytes_cache.remove(&evict);
            }
            self.artwork_bytes_cache.insert(url.clone(), bytes.clone());
            self.ui.images.insert_ambient_from_bytes(&url, &bytes);
            if matches_current_track && let Some(track) = self.ui.player.track.as_ref() {
                for thumb in &track.thumbnails {
                    if !thumb.url.is_empty() && thumb.url != url {
                        self.ui.images.alias_ambient(&url, &thumb.url);
                    }
                }
            }

            if is_track_cover && matches_current_track {
                self.set_room_ambient_url(Some(url.clone()));
                self.apply_track_flow_grid(&url);
            }
            let current_page_match = is_page_cover && page_gen == self.page_gen;
            if current_page_match {
                self.set_page_ambient_url(Some(url.clone()));
            }

            if let Some(seed) = seed_from_image_bytes(&bytes) {
                if is_track_cover && matches_current_track {
                    self.apply_track_seed(seed);
                }
                if current_page_match && matches!(self.ui.route, Route::Browse { .. }) {
                    self.ui.page_seed = seed;
                    self.rebuild_palette();
                }
            }
        }
    }

    fn populate_local_download_covers(&mut self) {
        let dir = PathBuf::from(&self.ui.downloads.directory);
        let tracks: Vec<(Option<String>, String)> = self
            .ui
            .downloads
            .tracks
            .values()
            .map(|t| (t.cover.clone(), t.video_id.clone()))
            .collect();
        for (cover_opt, _) in tracks {
            if let Some(raw) = cover_opt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !raw.starts_with("http://")
                && !raw.starts_with("https://")
            {
                let path = if Path::new(raw).is_absolute() {
                    PathBuf::from(raw)
                } else {
                    dir.join(raw)
                };
                if path.is_file() {
                    self.ui.images.insert_local_path(raw.to_owned(), &path);
                    self.ui
                        .images
                        .insert_local_path(path.to_string_lossy().into_owned(), &path);
                }
            }
        }

        let col_covers: Vec<String> = self
            .ui
            .downloads
            .collections
            .values()
            .filter_map(|c| c.cover.clone())
            .collect();
        for raw in col_covers {
            if !raw.starts_with("http://") && !raw.starts_with("https://") {
                let path = if Path::new(&raw).is_absolute() {
                    PathBuf::from(&raw)
                } else {
                    dir.join(&raw)
                };
                if path.is_file() {
                    self.ui.images.insert_local_path(raw, &path);
                    self.ui
                        .images
                        .insert_local_path(path.to_string_lossy().into_owned(), &path);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Palette & Stage Glow Helpers
    // -----------------------------------------------------------------------

    fn active_seed(&self) -> Seed {
        match &self.ui.route {
            Route::Browse { .. } if self.ui.page_seed != Seed::DEFAULT => self.ui.page_seed,
            _ if self.ui.track_seed != Seed::DEFAULT => self.ui.track_seed,
            _ => self.ui.page_seed,
        }
    }

    fn set_page_ambient_url(&mut self, next: Option<String>) {
        if self.ui.page_ambient_url == next {
            return;
        }
        if self.verify_dir.is_some() || next.is_none() {
            self.ui.prev_page_ambient_url = None;
            self.ui.page_ambient_url = next;
            self.ui.page_ambient_blend = 1.0;
            return;
        }
        if self.ui.page_ambient_url.is_some() {
            self.ui.prev_page_ambient_url = self.ui.page_ambient_url.take();
            self.ui.page_ambient_url = next;
            self.ui.page_ambient_blend = 0.0;
        } else {
            self.ui.prev_page_ambient_url = None;
            self.ui.page_ambient_url = next;
            self.ui.page_ambient_blend = 1.0;
        }
    }

    fn set_room_ambient_url(&mut self, next: Option<String>) {
        if self.ui.current_ambient_url == next {
            return;
        }
        if self.verify_dir.is_some() || next.is_none() {
            self.ui.prev_room_ambient_url = None;
            self.ui.current_ambient_url = next;
            self.ui.room_ambient_blend = 1.0;
            return;
        }
        if self.ui.current_ambient_url.is_some() {
            self.ui.prev_room_ambient_url = self.ui.current_ambient_url.take();
            self.ui.current_ambient_url = next;
            self.ui.room_ambient_blend = 0.0;
        } else {
            self.ui.prev_room_ambient_url = None;
            self.ui.current_ambient_url = next;
            self.ui.room_ambient_blend = 1.0;
        }
    }

    fn rebuild_palette(&mut self) {
        let next = self.active_seed();
        if self.verify_dir.is_some() {
            self.prev_seed = next;
            self.display_seed = next;
            self.target_seed = next;
            self.seed_blend = 1.0;
            self.ui.palette = Palette::from_scheme(
                next,
                self.ui.config.appearance.scheme,
                self.ui.system_dark,
                self.ui.config.appearance.colour_from_artwork,
            );
            return;
        }
        if next != self.target_seed {
            self.prev_seed = self.display_seed;
            self.target_seed = next;
            self.seed_blend = 0.0;
        }
        // Always re-apply immediately for scheme / colour_from_artwork toggle changes
        // while letting seed hue/chroma smoothly glide during album/track transitions.
        let seed_to_render = if self.seed_blend >= 1.0 {
            next
        } else {
            self.display_seed
        };
        self.ui.palette = Palette::from_scheme(
            seed_to_render,
            self.ui.config.appearance.scheme,
            self.ui.system_dark,
            self.ui.config.appearance.colour_from_artwork,
        );
    }

    fn fetch_sidebar_library_tab(&mut self, tab: SidebarLibraryTab) -> Task<AppMessage> {
        if !self.ui.account.signed_in || self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        self.ui.sidebar_library.loading = true;
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let lib_tab = match tab {
            SidebarLibraryTab::Playlists => ytmusic_core::LibraryTab::Playlists,
            SidebarLibraryTab::Albums => ytmusic_core::LibraryTab::Albums,
            SidebarLibraryTab::Artists => ytmusic_core::LibraryTab::Artists,
        };
        Task::perform(
            services::fetch_page_for_route(client, storage, Route::Library { tab: lib_tab }, false),
            move |result| AppMessage::SidebarLibraryLoaded { tab, result },
        )
    }

    fn fetch_all_sidebar_library(&mut self) -> Task<AppMessage> {
        if !self.ui.account.signed_in || self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        Task::batch([
            self.fetch_sidebar_library_tab(SidebarLibraryTab::Playlists),
            self.fetch_sidebar_library_tab(SidebarLibraryTab::Albums),
            self.fetch_sidebar_library_tab(SidebarLibraryTab::Artists),
        ])
    }

    fn apply_sidebar_library_page(
        &mut self,
        tab: SidebarLibraryTab,
        page: &Page,
        tasks: &mut Vec<Task<AppMessage>>,
    ) {
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        for section in &page.sections {
            for item in &section.items {
                let Some(browse) = item.browse.as_ref() else {
                    continue;
                };
                if browse.id.is_empty() || !seen.insert(browse.id.clone()) {
                    continue;
                }
                if let Some(url) = best_thumbnail(&item.thumbs, 120) {
                    self.enqueue_image_fetch(url.to_owned(), false, false, tasks);
                }
                items.push(item.clone());
            }
        }
        match tab {
            SidebarLibraryTab::Playlists => self.ui.sidebar_library.playlists = items,
            SidebarLibraryTab::Albums => self.ui.sidebar_library.albums = items,
            SidebarLibraryTab::Artists => self.ui.sidebar_library.artists = items,
        }
    }

    fn apply_track_flow_grid(&mut self, url: &str) {
        let Some(&next_grid) = self.ui.images.flow_grid(url) else {
            return;
        };
        if let Some(prev_target) = self.ui.stage.target_flow_grid {
            let blend = self.ui.stage.glow_blend.clamp(0.0, 1.0);
            if let Some(prev_start) = self.ui.stage.prev_flow_grid {
                let mut blended = [[0.0_f32; 4]; 64];
                for i in 0..64 {
                    for ch in 0..4 {
                        blended[i][ch] =
                            prev_start[i][ch] + (prev_target[i][ch] - prev_start[i][ch]) * blend;
                    }
                }
                self.ui.stage.prev_flow_grid = Some(blended);
            } else {
                self.ui.stage.prev_flow_grid = Some(prev_target);
            }
        } else {
            self.ui.stage.prev_flow_grid = Some(next_grid);
        }
        self.ui.stage.target_flow_grid = Some(next_grid);
    }

    fn apply_track_seed(&mut self, new_seed: Seed) {
        let dark_glow = Palette::forced_dark(new_seed).glow;
        let target = [
            color_to_f32(dark_glow[0]),
            color_to_f32(dark_glow[1]),
            color_to_f32(dark_glow[2]),
        ];
        let blend = self.ui.stage.glow_blend.clamp(0.0, 1.0);
        let mut current = [[0.0_f32; 4]; 3];
        for i in 0..3 {
            for ch in 0..4 {
                current[i][ch] = self.ui.stage.prev_glow[i][ch]
                    + (self.ui.stage.target_glow[i][ch] - self.ui.stage.prev_glow[i][ch]) * blend;
            }
        }
        self.ui.stage.prev_glow = current;
        self.ui.stage.target_glow = target;
        self.ui.stage.glow_blend = 0.0;
        self.ui.track_seed = new_seed;
        self.rebuild_palette();
    }

    // -----------------------------------------------------------------------
    // Playback Pipeline, Queue & Audio Events
    // -----------------------------------------------------------------------

    fn play_catalog_item(
        &mut self,
        item: Item,
        context_items: Vec<Item>,
        playlist_id: Option<String>,
    ) -> Task<AppMessage> {
        let Some(mut clicked_track) = QueueManager::track_from_item(&item) else {
            if let Some(ep) = item.play {
                return self.play_watch_endpoint(ep, true);
            }
            return Task::none();
        };
        self.enrich_track_local(&mut clicked_track);

        let mut queue_items: Vec<QueueItem> = context_items
            .iter()
            .filter_map(QueueManager::queue_item_from_item)
            .collect();
        for qi in &mut queue_items {
            self.enrich_track_local(&mut qi.track);
        }

        let current_idx = if let Some(pos) = queue_items
            .iter()
            .position(|q| q.track.id == clicked_track.id)
        {
            pos
        } else {
            queue_items.insert(
                0,
                QueueItem {
                    track: clicked_track.clone(),
                    set_video_id: item.set_video_id.clone(),
                    counterpart_id: None,
                    is_automix: false,
                },
            );
            0
        };

        let pid = playlist_id.or_else(|| clicked_track.playlist_id.clone());
        let fetch_watch = queue_items.len() <= 1 || pid.is_some();
        self.start_playback(
            clicked_track,
            Some(queue_items),
            Some(current_idx),
            pid,
            true,
            fetch_watch,
        )
    }

    fn play_watch_endpoint(&mut self, ep: WatchEndpoint, autoplay: bool) -> Task<AppMessage> {
        let page_tracks: Vec<Item> = self
            .ui
            .current_page
            .as_ref()
            .map(|p| {
                p.sections
                    .iter()
                    .flat_map(|s| s.items.iter().cloned())
                    .filter(|i| i.kind.is_playable_track() && !i.unavailable)
                    .collect()
            })
            .unwrap_or_default();

        let enriched = fast_endpoint(&ep, &page_tracks);

        if let Some(vid) = enriched.video_id.clone() {
            let mut track =
                page_tracks
                    .iter()
                    .find(|i| i.video_id.as_deref() == Some(vid.as_str()))
                    .and_then(QueueManager::track_from_item)
                    .or_else(|| {
                        self.ui.downloads.tracks.get(&vid).map(|dl| {
                            self.track_from_downloaded(dl, enriched.playlist_id.as_deref())
                        })
                    })
                    .unwrap_or_else(|| Track {
                        id: vid.clone(),
                        title: "Loading track…".to_owned(),
                        author: String::new(),
                        artists: Vec::new(),
                        album: None,
                        channel_id: None,
                        duration_seconds: 0,
                        thumbnails: Vec::new(),
                        like_status: LikeStatus::Unknown,
                        video_type: VideoType::MusicAudio,
                        is_live: false,
                        local_path: None,
                        local_cover_path: None,
                        playlist_id: enriched.playlist_id.clone(),
                    });
            self.enrich_track_local(&mut track);

            let single = vec![QueueItem {
                track: track.clone(),
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }];
            return self.start_playback(
                track,
                Some(single),
                Some(0),
                enriched.playlist_id.clone(),
                autoplay,
                true,
            );
        }

        if let Some(pid) = enriched.playlist_id.clone() {
            let clean_pid = normalize_playlist_id(&pid).to_owned();
            self.playback_gen = self.playback_gen.wrapping_add(1).max(1);
            let generation = self.playback_gen;
            self.settler.expect_playlist(clean_pid.clone());
            // Stop the currently playing track immediately so the previous song never keeps
            // playing while the newly clicked playlist loads its opening queue.
            self.services.audio.send(AudioCommand::Stop);

            self.pending_stream_autoplay = autoplay;
            self.pending_playlist_start = Some(clean_pid.clone());
            self.ui.player.state = if autoplay {
                PlaybackState::Loading
            } else {
                PlaybackState::Paused
            };

            let client = self.services.client.clone();
            let params = enriched.params.clone();
            return Task::perform(
                services::fetch_queue_for_watch(client, None, Some(clean_pid), params),
                move |opt| AppMessage::QueueLoaded {
                    generation,
                    parsed: opt.unwrap_or_default(),
                },
            );
        }

        Task::none()
    }

    fn play_current_collection(&mut self, shuffle: bool) -> Task<AppMessage> {
        let Some(page) = self.ui.current_page.as_ref() else {
            return Task::none();
        };
        let tracks: Vec<Item> = page
            .sections
            .iter()
            .flat_map(|s| s.items.iter().cloned())
            .filter(|i| i.kind.is_playable_track() && !i.unavailable)
            .collect();
        let pid = page
            .header
            .as_ref()
            .and_then(|h| h.playlist_id.clone())
            .or_else(|| {
                page.header
                    .as_ref()
                    .and_then(|h| h.play.as_ref().and_then(|e| e.playlist_id.clone()))
            });

        if tracks.is_empty() {
            if let Some(ep) = page.header.as_ref().and_then(|h| {
                if shuffle {
                    h.shuffle.clone().or_else(|| h.play.clone())
                } else {
                    h.play.clone()
                }
            }) {
                return self.play_watch_endpoint(ep, true);
            }
            return Task::none();
        }

        let mut qitems: Vec<QueueItem> = tracks
            .iter()
            .filter_map(QueueManager::queue_item_from_item)
            .collect();
        for qi in &mut qitems {
            self.enrich_track_local(&mut qi.track);
        }
        if qitems.is_empty() {
            return Task::none();
        }

        let mut tmp_queue = QueueManager::new();
        tmp_queue.set_queue(qitems, Some(0), pid.clone());
        if shuffle {
            tmp_queue.current_index = None;
            tmp_queue.toggle_shuffle(current_entropy_seed());
            tmp_queue.current_index = Some(0);
        }
        let first_track = tmp_queue.items[0].track.clone();
        self.queue = tmp_queue;
        self.start_playback(first_track, None, Some(0), pid, true, false)
    }

    fn play_downloaded_track(
        &mut self,
        video_id: &str,
        collection_id: Option<&str>,
    ) -> Task<AppMessage> {
        let scoped = self.scoped_downloaded_tracks(collection_id);
        let qitems: Vec<QueueItem> = scoped
            .iter()
            .map(|dl| QueueItem {
                track: self.track_from_downloaded(dl, collection_id),
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            })
            .collect();

        if let Some(idx) = qitems.iter().position(|q| q.track.id == video_id) {
            let track = qitems[idx].track.clone();
            return self.start_playback(
                track,
                Some(qitems),
                Some(idx),
                collection_id.map(str::to_owned),
                true,
                false,
            );
        }

        if let Some(dl) = self.ui.downloads.tracks.get(video_id).cloned() {
            let track = self.track_from_downloaded(&dl, collection_id);
            let q = vec![QueueItem {
                track: track.clone(),
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }];
            return self.start_playback(
                track,
                Some(q),
                Some(0),
                collection_id.map(str::to_owned),
                true,
                false,
            );
        }

        Task::none()
    }

    fn play_downloaded_collection(
        &mut self,
        collection_id: Option<&str>,
        shuffle: bool,
    ) -> Task<AppMessage> {
        let scoped = self.scoped_downloaded_tracks(collection_id);
        let qitems: Vec<QueueItem> = scoped
            .iter()
            .map(|dl| QueueItem {
                track: self.track_from_downloaded(dl, collection_id),
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            })
            .collect();
        if qitems.is_empty() {
            return Task::none();
        }

        let mut tmp_queue = QueueManager::new();
        tmp_queue.set_queue(qitems, Some(0), collection_id.map(str::to_owned));
        if shuffle {
            tmp_queue.current_index = None;
            tmp_queue.toggle_shuffle(current_entropy_seed());
            tmp_queue.current_index = Some(0);
        }
        let first_track = tmp_queue.items[0].track.clone();
        self.queue = tmp_queue;
        self.start_playback(
            first_track,
            None,
            Some(0),
            collection_id.map(str::to_owned),
            true,
            false,
        )
    }

    fn start_playback(
        &mut self,
        mut track: Track,
        queue_items: Option<Vec<QueueItem>>,
        current_idx: Option<usize>,
        playlist_id: Option<String>,
        autoplay: bool,
        fetch_watch_queue: bool,
    ) -> Task<AppMessage> {
        self.flush_pending_play_record();
        self.accumulated_play_secs = 0.0;
        self.recorded_current_play = false;
        self.last_play_tick = None;

        self.enrich_track_local(&mut track);
        self.playback_gen = self.playback_gen.wrapping_add(1).max(1);
        let generation = self.playback_gen;
        self.settler
            .expect_track(track.id.clone(), playlist_id.clone());

        if let Some(items) = queue_items {
            self.queue
                .set_queue(items, current_idx, playlist_id.clone());
        } else if let Some(idx) = current_idx {
            self.queue.current_index = Some(idx);
        }

        if let Some(cur) = self.queue.current_mut() {
            cur.track = track.clone();
        }

        // Stop the currently playing track immediately so the previous song never keeps
        // playing while the newly clicked track resolves its stream.
        self.services.audio.send(AudioCommand::Stop);

        self.pending_stream_autoplay = autoplay;
        self.pending_stream_start_secs = 0.0;
        self.pending_playlist_start = None;
        self.current_lyrics_browse_id = None;
        self.current_related_browse_id = None;
        self.current_video_url = None;
        self.current_video_headers.clear();
        self.preloaded_next_video_id = None;

        self.ab_loop.clear();
        self.sync_ab_loop();

        self.ui.scrub_preview_secs = None;
        self.ui.video_frame = None;
        self.ui.related_page = None;
        self.ui.related_loading = false;

        self.ui.player.track = Some(track.clone());
        self.ui.player.playlist_id = playlist_id
            .clone()
            .or_else(|| self.queue.playlist_id.clone());
        self.ui.player.state = if autoplay {
            PlaybackState::Loading
        } else {
            PlaybackState::Paused
        };
        self.ui.player.position_secs = 0.0;
        self.ui.player.duration_secs = f64::from(track.duration_seconds);
        self.ui.player.is_local = track.local_path.is_some()
            && (self.ui.config.downloads.offline_mode
                || self.ui.config.downloads.prefer_downloaded);
        self.ui.player.stream_codec = None;
        self.ui.player.stream_bitrate_kbps = None;
        self.ui.player.stream_video_quality = None;
        self.sync_queue_to_ui();

        self.ui.config.window.last_video_id = Some(track.id.clone());
        self.ui.config.window.last_playlist_id = self.ui.player.playlist_id.clone();
        self.config_dirty = true;

        self.ui.lyrics = ytmusic_ui::LyricsState {
            video_id: Some(track.id.clone()),
            loading: true,
            ..ytmusic_ui::LyricsState::default()
        };

        self.sync_audio_spectrum_and_video();

        let mut tasks = Vec::new();
        self.enqueue_track_cover_and_queue_images(&mut tasks);

        // 1. Resolve audio (and optional video) stream
        let want_video = self.wants_video_for_track(&track);
        let vid_for_stream = track.id.clone();
        let client_s = self.services.client.clone();
        let cache_s = self.services.stream_cache.clone();
        let dl_s = self.services.downloads.clone();
        let bin_dir = self.services.paths.bin_dir();
        let temp_dir = self.services.paths.cache_dir.clone();
        let cfg_s = self.ui.config.clone();
        tasks.push(Task::perform(
            services::resolve_playback_source(
                client_s,
                cache_s,
                dl_s,
                bin_dir,
                temp_dir,
                cfg_s,
                vid_for_stream.clone(),
                want_video,
            ),
            move |result| AppMessage::StreamResolved {
                generation,
                video_id: vid_for_stream,
                result,
            },
        ));

        // 2. Fetch watch-next queue / automix / lyrics+related browse IDs when online
        if fetch_watch_queue && !self.ui.config.downloads.offline_mode {
            let client_q = self.services.client.clone();
            let vid_q = Some(track.id.clone());
            let pid_q = playlist_id;
            tasks.push(Task::perform(
                services::fetch_queue_for_watch(client_q, vid_q, pid_q, None),
                move |opt| match opt {
                    Some(parsed) => AppMessage::QueueLoaded { generation, parsed },
                    None => AppMessage::Ui(UiMessage::Noop),
                },
            ));
        }

        // 3. Fetch timed / plain / studio-borrowed lyrics
        let client_l = self.services.client.clone();
        let storage_l = self.services.storage.clone();
        let track_l = track.clone();
        let vid_l = track.id.clone();
        let segs_l = self.counterpart_segments.clone();
        tasks.push(Task::perform(
            services::fetch_lyrics_pipeline(client_l, storage_l, track_l, None, segs_l),
            move |(lyrics, offset_secs)| AppMessage::LyricsLoaded {
                video_id: vid_l,
                lyrics,
                offset_secs,
            },
        ));

        tasks.push(self.push_integration_snapshot());
        batch_tasks(tasks)
    }

    fn reload_current_with_video(&mut self) -> Task<AppMessage> {
        let Some(track) = self.ui.player.track.clone() else {
            return Task::none();
        };
        if self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        self.pending_stream_autoplay = self.ui.is_playing();
        self.pending_stream_start_secs = self.ui.effective_position();
        let generation = self.playback_gen;
        let vid = track.id.clone();
        let client_s = self.services.client.clone();
        let cache_s = self.services.stream_cache.clone();
        let dl_s = self.services.downloads.clone();
        let bin_dir = self.services.paths.bin_dir();
        let temp_dir = self.services.paths.cache_dir.clone();
        let cfg_s = self.ui.config.clone();
        Task::perform(
            services::resolve_playback_source(
                client_s,
                cache_s,
                dl_s,
                bin_dir,
                temp_dir,
                cfg_s,
                vid.clone(),
                true,
            ),
            move |result| AppMessage::StreamResolved {
                generation,
                video_id: vid,
                result,
            },
        )
    }

    fn handle_stream_resolved(
        &mut self,
        generation: u64,
        video_id: String,
        result: Result<(AudioSource, Option<ytmusic_core::ResolvedStream>), String>,
    ) -> Task<AppMessage> {
        if generation != self.playback_gen {
            return Task::none();
        }
        match result {
            Ok((source, resolved_opt)) => {
                self.ui.player.is_local = source.is_local();
                if let Some(ref resolved) = resolved_opt {
                    self.ui.player.stream_codec = Some(resolved.codec.clone());
                    self.ui.player.stream_bitrate_kbps = resolved.bitrate_kbps;
                    self.ui.player.stream_video_quality = resolved.video_quality_label.clone();
                    self.current_video_url = resolved.video_url.clone();
                    self.current_video_headers = resolved.headers.clone();
                    if resolved.is_live {
                        if let Some(track) = self.ui.player.track.as_mut() {
                            track.is_live = true;
                            track.duration_seconds = 0;
                        }
                        if let Some(cur) = self.queue.current_mut() {
                            cur.track.is_live = true;
                            cur.track.duration_seconds = 0;
                        }
                        self.ui.player.duration_secs = 0.0;
                    }
                } else if let Some(dl) = self.ui.downloads.tracks.get(&video_id) {
                    self.ui.player.stream_codec = Some(dl.format.clone());
                    self.ui.player.stream_bitrate_kbps = dl.bitrate_kbps;
                }

                let start_secs = self.pending_stream_start_secs;
                self.pending_stream_start_secs = 0.0;

                self.services.audio.send(AudioCommand::Load {
                    generation,
                    source,
                    video_url: self.current_video_url.clone(),
                    video_headers: self.current_video_headers.clone(),
                    autoplay: self.pending_stream_autoplay,
                    start_secs,
                });
                self.sync_audio_spectrum_and_video();
                self.maybe_preload_next_local();
                self.push_integration_snapshot()
            }
            Err(err) => {
                self.ui.player.state = PlaybackState::Stopped;
                self.push_error_toast(format!("Couldn't play track: {err}"));
                self.push_integration_snapshot()
            }
        }
    }

    fn handle_queue_loaded(&mut self, generation: u64, parsed: ParsedQueue) -> Task<AppMessage> {
        if generation != self.playback_gen {
            return Task::none();
        }

        let starting_playlist = self.pending_playlist_start.take();

        self.counterpart_segments
            .extend(parsed.counterpart_segments);
        if parsed.lyrics_browse_id.is_some() {
            self.current_lyrics_browse_id = parsed.lyrics_browse_id.clone();
        }
        if parsed.related_browse_id.is_some() {
            self.current_related_browse_id = parsed.related_browse_id.clone();
        }

        let mut tasks = Vec::new();

        if parsed.items.is_empty() {
            if starting_playlist.is_some() {
                self.ui.player.state = PlaybackState::Stopped;
                self.push_error_toast("Couldn't load tracks for this playlist.");
                return self.push_integration_snapshot();
            }
        } else {
            // Case A: started from playlist-only endpoint (e.g. Library playlist / Album / Recap card)
            // — MUST replace any previously playing track & queue immediately!
            if starting_playlist.is_some() || self.ui.player.track.is_none() {
                let mut items = parsed.items;
                for qi in &mut items {
                    self.enrich_track_local(&mut qi.track);
                }
                let idx = parsed
                    .current_index
                    .filter(|&i| i < items.len())
                    .unwrap_or(0);
                let first_track = items[idx].track.clone();
                let pid = parsed.playlist_id.clone().or(starting_playlist);
                return self.start_playback(
                    first_track,
                    Some(items),
                    Some(idx),
                    pid,
                    self.pending_stream_autoplay,
                    false,
                );
            }

            // Case B: enrich single-track or placeholder metadata with watch-next items
            let current_vid = self.ui.player.track.as_ref().map(|t| t.id.clone());
            if let Some(ref vid) = current_vid
                && let Some(rich) = parsed.items.iter().find(|q| q.track.id == *vid)
                && let Some(cur) = self.ui.player.track.as_mut()
            {
                if cur.title == "Loading track…" || cur.title.is_empty() {
                    cur.title = rich.track.title.clone();
                }
                if cur.author.is_empty() {
                    cur.author = rich.track.author.clone();
                }
                if cur.artists.is_empty() {
                    cur.artists = rich.track.artists.clone();
                }
                if cur.album.is_none() {
                    cur.album = rich.track.album.clone();
                }
                if cur.channel_id.is_none() {
                    cur.channel_id = rich.track.channel_id.clone();
                }
                if rich.track.is_live {
                    cur.is_live = true;
                    cur.duration_seconds = 0;
                    self.ui.player.duration_secs = 0.0;
                } else if cur.duration_seconds == 0 {
                    cur.duration_seconds = rich.track.duration_seconds;
                    if self.ui.player.duration_secs <= 0.0 {
                        self.ui.player.duration_secs = f64::from(rich.track.duration_seconds);
                    }
                }
                if cur.thumbnails.is_empty() {
                    cur.thumbnails = rich.track.thumbnails.clone();
                }
                if cur.like_status == LikeStatus::Unknown {
                    cur.like_status = rich.track.like_status;
                }
            }

            if self.queue.items.len() <= 1 {
                let mut items = parsed.items;
                for qi in &mut items {
                    self.enrich_track_local(&mut qi.track);
                }
                let idx = current_vid
                    .as_deref()
                    .and_then(|vid| items.iter().position(|q| q.track.id == vid))
                    .or(parsed.current_index)
                    .filter(|&i| i < items.len())
                    .or(Some(0));
                let pid = parsed
                    .playlist_id
                    .clone()
                    .or_else(|| self.queue.playlist_id.clone());
                self.queue.set_queue(items, idx, pid);
                if let Some(cur_track) = self.ui.player.track.clone()
                    && let Some(cur_q) = self.queue.current_mut()
                {
                    cur_q.track = cur_track;
                }
                self.sync_queue_to_ui();
            }

            self.enqueue_track_cover_and_queue_images(&mut tasks);
            self.maybe_preload_next_local();
            tasks.push(self.push_integration_snapshot());
        }

        // Re-attempt lyrics when watch-next delivers a newly discovered lyrics_browse_id OR
        // official YouTube counterpart segmentMap that can upgrade plain/unsure MV lyrics.
        let needs_lyrics_upgrade = self.ui.player.track.as_ref().is_some_and(|t| {
            let has_counterpart = self.counterpart_segments.contains_key(&t.id);
            match self.ui.lyrics.lyrics.as_ref() {
                None => self.current_lyrics_browse_id.is_some() || has_counterpart,
                Some(l) => has_counterpart && (l.lines.is_empty() || l.unsure),
            }
        });
        if needs_lyrics_upgrade
            && !self.ui.lyrics.loading
            && let Some(track) = self.ui.player.track.clone()
        {
            self.ui.lyrics.loading = true;
            let vid = track.id.clone();
            tasks.push(Task::perform(
                services::fetch_lyrics_pipeline(
                    self.services.client.clone(),
                    self.services.storage.clone(),
                    track,
                    self.current_lyrics_browse_id.clone(),
                    self.counterpart_segments.clone(),
                ),
                move |(lyrics, offset_secs)| AppMessage::LyricsLoaded {
                    video_id: vid,
                    lyrics,
                    offset_secs,
                },
            ));
        }

        // Auto-load Related tab if currently open
        if self.ui.config.appearance.panel_open
            && self.ui.config.appearance.panel_tab == PanelTab::Related
            && self.ui.related_page.is_none()
            && !self.ui.related_loading
            && self.current_related_browse_id.is_some()
        {
            tasks.push(self.fetch_related_for_current());
        }

        batch_tasks(tasks)
    }

    fn handle_audio_event(&mut self, ev: AudioEvent) -> Task<AppMessage> {
        match ev {
            AudioEvent::StateChanged { generation, state } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                let now = Instant::now();
                if self.ui.player.state == PlaybackState::Playing && state != PlaybackState::Playing
                {
                    if let Some(prev) = self.last_play_tick.take() {
                        self.accumulated_play_secs +=
                            now.saturating_duration_since(prev).as_secs_f64().min(2.0);
                    }
                } else if state == PlaybackState::Playing {
                    self.last_play_tick = Some(now);
                }

                self.ui.player.state = state;
                if let Some(track) = self.ui.player.track.as_ref() {
                    let _ = self.settler.accepts(
                        Some(track.id.as_str()),
                        self.ui.player.playlist_id.as_deref(),
                        now,
                    );
                }
                self.push_integration_snapshot()
            }

            AudioEvent::Progress {
                generation,
                position_secs,
                duration_secs,
                is_live,
            } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.ui.player.position_secs = position_secs;
                let track_is_live =
                    is_live || self.ui.player.track.as_ref().is_some_and(|t| t.is_live);
                if track_is_live {
                    if let Some(track) = self.ui.player.track.as_mut()
                        && !track.is_live
                    {
                        track.is_live = true;
                        track.duration_seconds = 0;
                    }
                    if let Some(cur) = self.queue.current_mut()
                        && !cur.track.is_live
                    {
                        cur.track.is_live = true;
                        cur.track.duration_seconds = 0;
                    }
                    self.ui.player.duration_secs = 0.0;
                } else if duration_secs.is_finite() && duration_secs > 0.0 {
                    self.ui.player.duration_secs = duration_secs;
                }

                let now = Instant::now();
                if self.ui.player.state == PlaybackState::Playing {
                    if let Some(prev) = self.last_play_tick {
                        let dt = now.saturating_duration_since(prev).as_secs_f64().min(2.0);
                        self.accumulated_play_secs += dt;
                    }
                    self.last_play_tick = Some(now);
                    if self.accumulated_play_secs >= PLAY_RECORD_THRESHOLD_SECS
                        && !self.recorded_current_play
                    {
                        self.record_current_track_play();
                    }
                }

                if let Some(loop_start) = self.ab_loop.should_loop(position_secs, now) {
                    self.services.audio.send(AudioCommand::Seek(loop_start));
                    self.ui.player.position_secs = loop_start;
                }

                let eff_pos = self.ui.effective_position();
                let lyric_offset = self.ui.lyrics.offset_secs;
                let mut lyrics_line_changed = false;
                if let Some(lyrics) = self.ui.lyrics.lyrics.as_ref()
                    && !lyrics.lines.is_empty()
                {
                    let next_active = active_line_index(&lyrics.lines, eff_pos, lyric_offset);
                    if next_active != self.ui.lyrics.active_line {
                        self.ui.lyrics.active_line = next_active;
                        lyrics_line_changed = true;
                    }
                }

                let mut tasks = Vec::new();
                if lyrics_line_changed {
                    let scroll_task = self.sync_lyrics_scroll(false);
                    tasks.push(scroll_task);
                }

                // Warm next track stream cache ~12 seconds before track end for seamless gapless switch
                if !track_is_live
                    && self.ui.player.duration_secs > 15.0
                    && (self.ui.player.duration_secs - position_secs) <= 12.0
                    && let Some(warm_task) = self.maybe_warm_next_stream()
                {
                    tasks.push(warm_task);
                }

                // Throttled live snapshot push to OS integrations
                let should_push = self.last_integration_push.is_none_or(|prev| {
                    now.saturating_duration_since(prev) >= INTEGRATION_PROGRESS_THROTTLE
                });
                if should_push {
                    tasks.push(self.push_integration_snapshot());
                }

                batch_tasks(tasks)
            }

            AudioEvent::TrackEnded { generation, .. } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.flush_pending_play_record();

                if self.sleep.on_track_ended() {
                    self.ui.sound.sleep_label = None;
                    self.ui.sound.sleep_end_of_track = false;
                    self.ui.player.state = PlaybackState::Paused;
                    self.services.audio.send(AudioCommand::Pause);
                    self.push_info_toast("Sleep timer finished — playback paused.");
                    return self.push_integration_snapshot();
                }

                if let Some(next) = self.queue.advance().cloned() {
                    let idx = self.queue.current_index;
                    let pid = self.queue.playlist_id.clone();
                    return self.start_playback(next.track, None, idx, pid, true, false);
                }

                self.ui.player.state = PlaybackState::Stopped;
                self.ui.player.position_secs = 0.0;
                self.push_integration_snapshot()
            }

            AudioEvent::Spectrum(frame) => {
                if self.verify_dir.is_none() {
                    self.ui.spectrum = frame;
                }
                Task::none()
            }

            AudioEvent::VideoFrame(frame) => {
                self.ui.video_frame = Some(frame);
                Task::none()
            }

            AudioEvent::Error {
                generation,
                message,
            } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.ui.player.state = PlaybackState::Stopped;
                self.push_error_toast(format!("Audio playback error: {message}"));
                let mut tasks = vec![self.push_integration_snapshot()];
                if let Some(vid) = self.ui.player.track.as_ref().map(|t| t.id.clone()) {
                    let cache = self.services.stream_cache.clone();
                    tasks.push(Task::perform(
                        async move {
                            cache.invalidate(&vid).await;
                        },
                        |()| AppMessage::Ui(UiMessage::Noop),
                    ));
                }
                Task::batch(tasks)
            }
        }
    }

    fn toggle_play_pause(&mut self) -> Task<AppMessage> {
        match self.ui.player.state {
            PlaybackState::Playing => {
                if let Some(prev) = self.last_play_tick.take() {
                    self.accumulated_play_secs += Instant::now()
                        .saturating_duration_since(prev)
                        .as_secs_f64()
                        .min(2.0);
                }
                self.ui.player.state = PlaybackState::Paused;
                self.services.audio.send(AudioCommand::Pause);
                self.push_integration_snapshot()
            }
            PlaybackState::Paused | PlaybackState::Buffering | PlaybackState::Loading => {
                self.ui.player.state = PlaybackState::Playing;
                self.last_play_tick = Some(Instant::now());
                self.services.audio.send(AudioCommand::Play);
                self.push_integration_snapshot()
            }
            PlaybackState::Stopped => {
                if let Some(track) = self.ui.player.track.clone() {
                    let idx = self.queue.current_index;
                    let pid = self.queue.playlist_id.clone();
                    return self.start_playback(track, None, idx, pid, true, false);
                }
                if let Some(first) = self.queue.items.first().cloned() {
                    let pid = self.queue.playlist_id.clone();
                    return self.start_playback(first.track, None, Some(0), pid, true, false);
                }
                Task::none()
            }
        }
    }

    fn seek_to(&mut self, secs: f64) -> Task<AppMessage> {
        if !secs.is_finite() || self.ui.player.track.as_ref().is_some_and(|t| t.is_live) {
            return Task::none();
        }
        let max_dur = if self.ui.player.duration_secs > 0.0 {
            self.ui.player.duration_secs
        } else {
            secs.max(0.0)
        };
        let target = secs.clamp(0.0, max_dur);
        self.ab_loop.notify_seek(Instant::now());
        self.ui.player.position_secs = target;
        self.services.audio.send(AudioCommand::Seek(target));
        let lyric_offset = self.ui.lyrics.offset_secs;
        if let Some(lyrics) = self.ui.lyrics.lyrics.as_ref()
            && !lyrics.lines.is_empty()
        {
            let next_active = active_line_index(&lyrics.lines, target, lyric_offset);
            self.ui.lyrics.active_line = next_active;
            self.ui.lyrics.manual_scroll = false;
        }
        let scroll_task = self.sync_lyrics_scroll(false);
        Task::batch([self.push_integration_snapshot(), scroll_task])
    }

    /// Returns `(scrollable_id, large_stage_mode)` when synced lyrics are currently on screen.
    fn visible_lyrics_scroller(&self) -> Option<(&'static str, bool)> {
        if self.ui.stage.open {
            if self.ui.stage.show_lyrics {
                Some((STAGE_LYRICS_SCROLL_ID, true))
            } else {
                None
            }
        } else if self.ui.config.appearance.panel_open
            && self.ui.config.appearance.panel_tab == PanelTab::Lyrics
            && self.ui.viewport_w >= 880.0
        {
            Some((LYRICS_SCROLLABLE_ID, false))
        } else {
            None
        }
    }

    /// Computes the target vertical scroll offset (px) that places `active_idx` cleanly into
    /// the upper-middle focal zone (~30% from the top) of the Side Panel or Stage lyrics column.
    fn compute_lyric_target_y(&self, active_idx: usize, large: bool) -> f32 {
        let Some(lyrics) = self.ui.lyrics.lyrics.as_ref() else {
            return 0.0;
        };
        if lyrics.lines.is_empty() {
            return 0.0;
        }

        let font_size: f32 = if large { 28.0 } else { 18.0 };
        let line_spacing: f32 = if large { 22.0 } else { 16.0 };
        let pad_top: f32 = if large { 72.0 } else { 28.0 };
        let line_h = font_size * 1.32;
        let btn_v_pad = 4.0_f32;

        let text_col_w = if large {
            let right_w = if self.ui.viewport_w >= 900.0 {
                self.ui.viewport_w * 0.50
            } else {
                self.ui.viewport_w - 48.0
            };
            (right_w - 72.0).max(220.0)
        } else {
            let panel_w = self.ui.config.appearance.panel_width.clamp(290.0, 440.0);
            (panel_w - 52.0).max(180.0)
        };
        let chars_per_line = (text_col_w / (font_size * 0.55)).floor().max(10.0) as usize;

        let mut y = pad_top;
        let clamped_idx = active_idx.min(lyrics.lines.len().saturating_sub(1));
        for line in &lyrics.lines[..clamped_idx] {
            let chars = line.text.trim().chars().count().max(1);
            let wrapped = chars.div_ceil(chars_per_line).max(1) as f32;
            y += wrapped * line_h + btn_v_pad + line_spacing;
        }

        let active_chars = lyrics.lines[clamped_idx].text.trim().chars().count().max(1);
        let active_h = (active_chars.div_ceil(chars_per_line).max(1) as f32) * line_h + btn_v_pad;

        let viewport_lyrics_h = if large {
            (self.ui.viewport_h - 190.0).max(240.0)
        } else {
            (self.ui.viewport_h - 250.0).max(220.0)
        };
        let focal_y = viewport_lyrics_h * 0.32;

        (y + active_h * 0.5 - focal_y).max(0.0)
    }

    /// Updates `lyrics_scroll_target_y` from `active_line` and optionally jumps immediately
    /// (used when switching to Lyrics or opening Stage; normal playback glides smoothly in `AnimationTick`).
    fn sync_lyrics_scroll(&mut self, immediate: bool) -> Task<AppMessage> {
        if self.verify_dir.is_some()
            || self.ui.lyrics.manual_scroll
            || self.ui.lyrics.card_picker_open
            || self.ui.lyrics.lining_up
        {
            return Task::none();
        }
        let Some((scroll_id, large)) = self.visible_lyrics_scroller() else {
            return Task::none();
        };
        let Some(active_idx) = self.ui.lyrics.active_line else {
            return Task::none();
        };

        let target = self.compute_lyric_target_y(active_idx, large);
        self.lyrics_scroll_target_y = target;

        if immediate {
            self.ui.lyrics.scroll_y = target;
            self.last_programmatic_lyric_scroll = Some(Instant::now());
            return operation::scroll_to(
                widget::Id::new(scroll_id),
                AbsoluteOffset {
                    x: None,
                    y: Some(target),
                },
            );
        }

        Task::none()
    }

    fn flush_pending_play_record(&mut self) {
        if self.ui.player.state == PlaybackState::Playing
            && let Some(prev) = self.last_play_tick.take()
        {
            self.accumulated_play_secs += Instant::now()
                .saturating_duration_since(prev)
                .as_secs_f64()
                .min(2.0);
        }
        if self.accumulated_play_secs >= PLAY_RECORD_THRESHOLD_SECS && !self.recorded_current_play {
            self.record_current_track_play();
        }
    }

    fn record_current_track_play(&mut self) {
        if self.verify_dir.is_some() {
            self.recorded_current_play = true;
            return;
        }
        let Some(track) = self.ui.player.track.as_ref() else {
            return;
        };
        let recorded_secs = if track.duration_seconds >= 20 {
            track.duration_seconds
        } else {
            (self.accumulated_play_secs.round() as u32).max(20)
        };
        let record = PlayRecord {
            at_ms: chrono::Utc::now().timestamp_millis(),
            video_id: track.id.clone(),
            title: track.title.clone(),
            artists: track.artists.clone(),
            album: track.album.clone(),
            thumb: best_thumbnail(&track.thumbnails, 240)
                .map(str::to_owned)
                .or_else(|| track.local_cover_path.clone()),
            seconds: recorded_secs,
            is_podcast: is_podcast_track(track),
            playlist_id: track
                .playlist_id
                .clone()
                .or_else(|| self.queue.playlist_id.clone()),
            channel_id: track.channel_id.clone(),
        };
        if let Err(err) = self.services.storage.record_play(&record) {
            tracing::warn!("failed to persist play record: {err}");
        }
        self.recorded_current_play = true;
    }

    fn maybe_preload_next_local(&mut self) {
        let Some(next) = self.queue.next_item() else {
            self.services.audio.send(AudioCommand::PreloadNext(None));
            return;
        };
        let next_vid = next.track.id.clone();
        if let Some(local_path) = self.services.downloads.resolve_local_file(&next_vid) {
            self.preloaded_next_video_id = Some(next_vid.clone());
            self.services
                .audio
                .send(AudioCommand::PreloadNext(Some(AudioSource::LocalFile {
                    path: local_path,
                    video_id: next_vid,
                })));
        }
    }

    fn maybe_warm_next_stream(&mut self) -> Option<Task<AppMessage>> {
        let next = self.queue.next_item()?;
        let next_vid = next.track.id.clone();
        if self.preloaded_next_video_id.as_deref() == Some(next_vid.as_str()) {
            return None;
        }
        self.preloaded_next_video_id = Some(next_vid.clone());

        if let Some(local_path) = self.services.downloads.resolve_local_file(&next_vid) {
            self.services
                .audio
                .send(AudioCommand::PreloadNext(Some(AudioSource::LocalFile {
                    path: local_path,
                    video_id: next_vid,
                })));
            return None;
        }

        if self.ui.config.downloads.offline_mode {
            return None;
        }

        let client = self.services.client.clone();
        let cache = self.services.stream_cache.clone();
        let dl = self.services.downloads.clone();
        let bin_dir = self.services.paths.bin_dir();
        let temp_dir = self.services.paths.cache_dir.clone();
        let cfg = self.ui.config.clone();

        Some(Task::perform(
            async move {
                let _ = services::resolve_playback_source(
                    client, cache, dl, bin_dir, temp_dir, cfg, next_vid, false,
                )
                .await;
            },
            |()| AppMessage::Ui(UiMessage::Noop),
        ))
    }

    fn fetch_related_for_current(&mut self) -> Task<AppMessage> {
        let Some(track) = self.ui.player.track.as_ref() else {
            return Task::none();
        };
        if self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        let Some(browse_id) = self.current_related_browse_id.clone() else {
            return Task::none();
        };
        self.ui.related_loading = true;
        let video_id = track.id.clone();
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let route = Route::Browse {
            target: BrowseTarget {
                id: browse_id,
                params: None,
                kind: None,
            },
        };
        Task::perform(
            services::fetch_page_for_route(client, storage, route, false),
            move |result| AppMessage::RelatedLoaded { video_id, result },
        )
    }

    // -----------------------------------------------------------------------
    // OS Integration Event Handling & Sync
    // -----------------------------------------------------------------------

    fn handle_integration_event(&mut self, ev: IntegrationEvent) -> Task<AppMessage> {
        match ev {
            IntegrationEvent::Play => {
                if self.ui.player.state != PlaybackState::Playing {
                    self.toggle_play_pause()
                } else {
                    Task::none()
                }
            }
            IntegrationEvent::Pause => {
                if self.ui.player.state == PlaybackState::Playing {
                    self.toggle_play_pause()
                } else {
                    Task::none()
                }
            }
            IntegrationEvent::TogglePlayPause => self.toggle_play_pause(),
            IntegrationEvent::Stop => {
                self.flush_pending_play_record();
                self.services.audio.send(AudioCommand::Stop);
                self.ui.player.state = PlaybackState::Stopped;
                self.ui.player.position_secs = 0.0;
                self.push_integration_snapshot()
            }
            IntegrationEvent::Next => self.handle_ui(UiMessage::NextTrack),
            IntegrationEvent::Previous => self.handle_ui(UiMessage::PreviousTrack),
            IntegrationEvent::SeekTo(secs) => self.seek_to(secs),
            IntegrationEvent::SeekBy(delta) => {
                self.seek_to((self.ui.effective_position() + delta).max(0.0))
            }
            IntegrationEvent::SetVolume(vol) => {
                let _ = self.handle_ui(UiMessage::SetVolume(vol));
                self.handle_ui(UiMessage::CommitVolume)
            }
            IntegrationEvent::VolumeDelta(delta) => {
                let vol = (self.ui.player.volume + delta).clamp(0.0, 1.0);
                let _ = self.handle_ui(UiMessage::SetVolume(vol));
                self.handle_ui(UiMessage::CommitVolume)
            }
            IntegrationEvent::ToggleMute => self.handle_ui(UiMessage::ToggleMute),
            IntegrationEvent::SetRepeat(mode) => {
                self.queue.repeat = mode;
                self.ui.player.repeat = mode;
                self.push_integration_snapshot()
            }
            IntegrationEvent::CycleRepeat => self.handle_ui(UiMessage::CycleRepeat),
            IntegrationEvent::ToggleShuffle => self.handle_ui(UiMessage::ToggleShuffle),
            IntegrationEvent::SetLike(status) => {
                if let Some(vid) = self.ui.player.track.as_ref().map(|t| t.id.clone()) {
                    return self.rate_video(vid, status);
                }
                Task::none()
            }
            IntegrationEvent::ToggleLike => self.handle_ui(UiMessage::ToggleLikeCurrent),
            IntegrationEvent::ToggleDislike => self.handle_ui(UiMessage::ToggleDislikeCurrent),
            IntegrationEvent::PlayQueueIndex(idx) => self.handle_ui(UiMessage::PlayQueueIndex(idx)),
            IntegrationEvent::PlayVideo {
                video_id,
                playlist_id,
            } => self.play_watch_endpoint(
                WatchEndpoint {
                    video_id: Some(video_id),
                    playlist_id,
                    params: None,
                    index: None,
                },
                true,
            ),
            IntegrationEvent::ShowMainWindow => {
                if let Some(id) = self.main_window {
                    return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
                }
                let settings = window::Settings {
                    size: Size::new(
                        self.ui.config.window.width.clamp(760.0, 3840.0),
                        self.ui.config.window.height.clamp(540.0, 2160.0),
                    ),
                    min_size: Some(Size::new(760.0, 540.0)),
                    decorations: false,
                    icon: create_app_icon(),
                    platform_specific: platform_window_settings(),
                    exit_on_close_request: false,
                    ..window::Settings::default()
                };
                let (id, task) = window::open(settings);
                self.main_window = Some(id);
                task.map(AppMessage::WindowOpened)
            }
            IntegrationEvent::ToggleMiniplayer => self.toggle_miniplayer(),
            IntegrationEvent::QuitApp => self.begin_shutdown(),
            IntegrationEvent::CompanionAuthRequested {
                app_id,
                app_name,
                app_version,
                code,
            } => {
                self.ui.modal = Some(ModalKind::CompanionPairing {
                    app_id,
                    app_name,
                    app_version,
                    code,
                });
                if let Some(id) = self.main_window {
                    return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
                }
                Task::none()
            }
        }
    }

    fn apply_integrations_config(&mut self) -> Task<AppMessage> {
        if self.verify_dir.is_some() {
            return Task::none();
        }
        self.services.integrations.apply_config(&self.ui.config);
        self.sync_integration_health_from_lock();
        Task::none()
    }

    fn push_integration_snapshot(&mut self) -> Task<AppMessage> {
        if self.verify_dir.is_some() {
            return Task::none();
        }
        self.last_integration_push = Some(Instant::now());
        self.services
            .integrations
            .update_snapshot(self.ui.player.clone());
        Task::none()
    }

    fn sync_integration_health_from_lock(&mut self) {
        let h = self.services.integrations.health();
        self.ui.integrations.media_controls_err = h.media_controls;
        self.ui.integrations.discord_err = h.discord;
        self.ui.integrations.tray_err = h.tray;
        self.ui.integrations.hotkeys_err = h.hotkeys;
        self.ui.integrations.lastfm_err = h.lastfm;
        self.ui.integrations.companion_err = h.companion;
        self.ui.integrations.companion_apps = self
            .services
            .integrations
            .authorized_companion_apps()
            .into_iter()
            .map(|a| (a.app_id, a.app_name, a.app_version))
            .collect();
    }

    // -----------------------------------------------------------------------
    // Helper Actions (Mutations, Auth, Lyrics, Sound, Downloads, Modals)
    // -----------------------------------------------------------------------

    fn toggle_miniplayer(&mut self) -> Task<AppMessage> {
        if let Some(id) = self.mini_window.take() {
            self.ui.miniplayer_open = false;
            return window::close(id);
        }
        let w = self.ui.config.window.mini_width.clamp(200.0, 900.0);
        let h = self.ui.config.window.mini_height.clamp(96.0, 900.0);
        self.ui.miniplayer_size = (w, h);
        let level = if self.ui.config.window.mini_always_on_top {
            window::Level::AlwaysOnTop
        } else {
            window::Level::Normal
        };
        let settings = window::Settings {
            size: Size::new(w, h),
            min_size: Some(Size::new(200.0, 96.0)),
            level,
            decorations: false,
            icon: create_app_icon(),
            platform_specific: platform_window_settings(),
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        let (id, open_task) = window::open(settings);
        self.mini_window = Some(id);
        self.ui.miniplayer_open = true;
        open_task.map(AppMessage::WindowOpened)
    }

    fn submit_search_query(&mut self, query: String) -> Task<AppMessage> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let _ = self.services.storage.record_search(&query, now_ms);
        self.ui.search.history = self
            .services
            .storage
            .list_search_history(20)
            .unwrap_or_default();
        self.ui.search.focused = false;
        self.navigate_to(
            Route::Search {
                query,
                params: None,
            },
            true,
        )
    }

    fn rate_video(&mut self, video_id: String, next_status: LikeStatus) -> Task<AppMessage> {
        if !self.require_signed_in_toast("rate songs") {
            return Task::none();
        }
        self.ui.like_overrides.insert(video_id.clone(), next_status);
        if let Some(track) = self.ui.player.track.as_mut()
            && track.id == video_id
        {
            track.like_status = next_status;
        }
        for qi in &mut self.queue.items {
            if qi.track.id == video_id {
                qi.track.like_status = next_status;
            }
        }
        self.sync_queue_to_ui();

        let client = self.services.client.clone();
        let label = match next_status {
            LikeStatus::Like => "Added to Liked songs",
            LikeStatus::Dislike => "Disliked track",
            LikeStatus::Indifferent | LikeStatus::Unknown => "Removed rating",
        };
        let msg = label.to_owned();
        Task::batch([
            self.push_integration_snapshot(),
            Task::perform(
                async move {
                    client
                        .like(&video_id, next_status)
                        .await
                        .map(|()| msg)
                        .map_err(|e| format!("Failed to update rating: {e}"))
                },
                |result| AppMessage::MutationFinished {
                    result,
                    refresh_page: false,
                },
            ),
        ])
    }

    fn toggle_save_current_collection(&mut self) -> Task<AppMessage> {
        if !self.require_signed_in_toast("save collections to your library") {
            return Task::none();
        }
        let Some(page) = self.ui.current_page.as_mut() else {
            return Task::none();
        };
        let Some(header) = page.header.as_mut() else {
            return Task::none();
        };
        let currently_saved = header.saved.unwrap_or(false);
        let next_saved = !currently_saved;

        // Check for library feedback token on first matching item if present
        let token = page
            .sections
            .iter()
            .flat_map(|s| s.items.iter())
            .find_map(|i| {
                i.library_tokens.as_ref().map(|(add, remove)| {
                    if next_saved {
                        add.clone()
                    } else {
                        remove.clone()
                    }
                })
            });

        header.saved = Some(next_saved);
        if let Some(tok) = token {
            let client = self.services.client.clone();
            let msg = if next_saved {
                "Saved to Library"
            } else {
                "Removed from Library"
            }
            .to_owned();
            return Task::perform(
                async move {
                    client
                        .library_feedback(&tok)
                        .await
                        .map(|()| msg)
                        .map_err(|e| format!("Library update failed: {e}"))
                },
                |result| AppMessage::MutationFinished {
                    result,
                    refresh_page: false,
                },
            );
        }

        self.push_info_toast(if next_saved {
            "Saved to Library"
        } else {
            "Removed from Library"
        });
        Task::none()
    }

    fn toggle_subscribe_current_artist(&mut self) -> Task<AppMessage> {
        if !self.require_signed_in_toast("subscribe to artists") {
            return Task::none();
        }
        let Some(ch) = self
            .ui
            .current_page
            .as_mut()
            .and_then(|p| p.header.as_mut())
            .and_then(|h| h.channel.as_mut())
        else {
            return Task::none();
        };
        let next_sub = !ch.subscribed;
        ch.subscribed = next_sub;
        let channel_id = ch.id.clone();
        let client = self.services.client.clone();
        let msg = if next_sub {
            "Subscribed to artist"
        } else {
            "Unsubscribed from artist"
        }
        .to_owned();
        Task::perform(
            async move {
                client
                    .subscribe(&channel_id, next_sub)
                    .await
                    .map(|()| msg)
                    .map_err(|e| format!("Subscription update failed: {e}"))
            },
            |result| AppMessage::MutationFinished {
                result,
                refresh_page: false,
            },
        )
    }

    fn toggle_pin_current_header(&mut self) -> Task<AppMessage> {
        let Route::Browse { target } = self.ui.route.clone() else {
            return Task::none();
        };
        let id = target.id.clone();
        if self.ui.is_pinned(&id) {
            let _ = self.services.storage.remove_pin(&id);
            self.ui.pins = self.services.storage.list_pins().unwrap_or_default();
            self.push_info_toast("Unpinned from sidebar");
            return Task::none();
        }
        let Some(header) = self
            .ui
            .current_page
            .as_ref()
            .and_then(|p| p.header.as_ref())
        else {
            return Task::none();
        };
        let pin = PinnedItem {
            id,
            kind: header.kind,
            title: header.title.clone(),
            subtitle: header
                .subtitle
                .clone()
                .or_else(|| header.by.first().map(|l| l.text.clone()))
                .unwrap_or_default(),
            thumb: best_thumbnail(&header.thumbs, 120).map(str::to_owned),
            browse: target,
            playlist_id: header.playlist_id.clone(),
        };
        let _ = self.services.storage.add_pin(&pin);
        self.ui.pins = self.services.storage.list_pins().unwrap_or_default();
        self.push_info_toast(format!("Pinned \"{}\"", pin.title));
        let mut tasks = Vec::new();
        self.enqueue_pin_images(&mut tasks);
        batch_tasks(tasks)
    }

    fn toggle_pin_item(&mut self, item: Item) -> Task<AppMessage> {
        let Some(browse) = item.browse.clone() else {
            return Task::none();
        };
        if self.ui.is_pinned(&browse.id) {
            let _ = self.services.storage.remove_pin(&browse.id);
            self.ui.pins = self.services.storage.list_pins().unwrap_or_default();
            self.push_info_toast("Unpinned from sidebar");
            return Task::none();
        }
        let subtitle = item
            .artists
            .iter()
            .map(|a| a.text.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let pin = PinnedItem {
            id: browse.id.clone(),
            kind: item.kind,
            title: item.title.clone(),
            subtitle,
            thumb: best_thumbnail(&item.thumbs, 120).map(str::to_owned),
            browse,
            playlist_id: item.playlist_id.clone(),
        };
        let _ = self.services.storage.add_pin(&pin);
        self.ui.pins = self.services.storage.list_pins().unwrap_or_default();
        self.push_info_toast(format!("Pinned \"{}\"", pin.title));
        let mut tasks = Vec::new();
        self.enqueue_pin_images(&mut tasks);
        batch_tasks(tasks)
    }

    fn handle_confirm_modal(&mut self) -> Task<AppMessage> {
        self.ui.modal = None;
        let Some(pending) = self.pending_confirm.take() else {
            return Task::none();
        };
        match pending {
            PendingConfirm::DeletePlaylist { playlist_id, title } => {
                let client = self.services.client.clone();
                let mut tasks = Vec::new();
                if matches!(self.ui.route, Route::Browse { .. }) {
                    tasks.push(self.navigate_to(
                        Route::Library {
                            tab: ytmusic_core::LibraryTab::Playlists,
                        },
                        false,
                    ));
                }
                tasks.push(Task::perform(
                    async move {
                        client
                            .delete_playlist(&playlist_id)
                            .await
                            .map(|()| format!("Deleted playlist \"{title}\""))
                            .map_err(|e| format!("Failed to delete playlist: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: true,
                    },
                ));
                batch_tasks(tasks)
            }
            PendingConfirm::RemoveDownloadedCollection {
                collection_id,
                title,
            } => {
                let dl = self.services.downloads.clone();
                let mut tasks = Vec::new();
                if matches!(
                    &self.ui.route,
                    Route::Downloads {
                        collection_id: Some(cur),
                    } if cur == &collection_id
                ) {
                    tasks.push(self.navigate_to(
                        Route::Downloads {
                            collection_id: None,
                        },
                        false,
                    ));
                }
                tasks.push(Task::perform(
                    async move {
                        dl.remove_collection(&collection_id)
                            .await
                            .map(|()| format!("Removed \"{title}\" from Downloads"))
                            .map_err(|e| format!("Failed to remove collection: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: false,
                    },
                ));
                batch_tasks(tasks)
            }
        }
    }

    fn handle_modal_playlist_submit(&mut self) -> Task<AppMessage> {
        let Some(modal) = self.ui.modal.as_mut() else {
            return Task::none();
        };
        match modal {
            ModalKind::CreatePlaylist {
                title,
                description,
                busy,
                error,
            } => {
                let clean_title = title.trim().to_owned();
                if clean_title.is_empty() {
                    *error = Some("Enter a playlist title.".to_owned());
                    return Task::none();
                }
                let desc = description.trim().to_owned();
                *busy = true;
                *error = None;
                let client = self.services.client.clone();
                Task::perform(
                    async move {
                        client
                            .create_playlist(&clean_title, &desc, "PRIVATE", &[])
                            .await
                            .map(|_| format!("Created playlist \"{clean_title}\""))
                            .map_err(|e| format!("Failed to create playlist: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: true,
                    },
                )
            }
            ModalKind::RenamePlaylist {
                playlist_id,
                title,
                description,
                busy,
                error,
            } => {
                let clean_title = title.trim().to_owned();
                if clean_title.is_empty() {
                    *error = Some("Enter a playlist title.".to_owned());
                    return Task::none();
                }
                let pid = playlist_id.clone();
                let desc = description.trim().to_owned();
                *busy = true;
                *error = None;
                let client = self.services.client.clone();
                Task::perform(
                    async move {
                        client
                            .rename_playlist(&pid, &clean_title, Some(&desc))
                            .await
                            .map(|()| format!("Updated playlist \"{clean_title}\""))
                            .map_err(|e| format!("Failed to update playlist: {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: true,
                    },
                )
            }
            _ => Task::none(),
        }
    }

    fn handle_modal_toggle_track_in_playlist(
        &mut self,
        arg_playlist_id: String,
        arg_video_id: String,
        arg_flag: bool,
    ) -> Task<AppMessage> {
        // Resolve the true `(playlist_id, video_id, currently_contains)` against the active
        // AddToPlaylist modal state so parameter order stays resilient even if a caller swaps them.
        let (actual_pid, actual_vid, already_in) = match self.ui.modal.as_mut() {
            Some(ModalKind::AddToPlaylist {
                video_id: modal_vid,
                options,
                ..
            }) => {
                if let Some(opt) = options.iter_mut().find(|o| o.id == arg_playlist_id) {
                    let was_in = opt.contains;
                    if !was_in {
                        opt.contains = true;
                    }
                    (opt.id.clone(), modal_vid.clone(), was_in)
                } else if let Some(opt) = options.iter_mut().find(|o| o.id == arg_video_id) {
                    let was_in = opt.contains;
                    if !was_in {
                        opt.contains = true;
                    }
                    (opt.id.clone(), modal_vid.clone(), was_in)
                } else {
                    (arg_playlist_id, arg_video_id, arg_flag)
                }
            }
            _ => (arg_playlist_id, arg_video_id, arg_flag),
        };

        if already_in {
            self.push_info_toast("Already in playlist — open the playlist to remove tracks.");
            return Task::none();
        }

        let client = self.services.client.clone();
        Task::perform(
            async move {
                client
                    .add_to_playlist(&actual_pid, &[actual_vid])
                    .await
                    .map(|()| "Added to playlist".to_owned())
                    .map_err(|e| format!("Failed to add to playlist: {e}"))
            },
            |result| AppMessage::MutationFinished {
                result,
                refresh_page: false,
            },
        )
    }

    fn cancel_active_signin(&mut self) {
        if let Some(flag) = self.signin_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn launch_interactive_signin(&mut self) -> Task<AppMessage> {
        self.cancel_active_signin();
        let cancel = Arc::new(AtomicBool::new(false));
        self.signin_cancel = Some(Arc::clone(&cancel));
        if let Some(ModalKind::SignIn { busy, error, .. }) = self.ui.modal.as_mut() {
            *busy = true;
            *error = None;
        }
        Task::perform(
            async move {
                ytmusic_auth::run_interactive_signin(cancel)
                    .await
                    .map_err(|e| e.to_string())
            },
            AppMessage::SignInFinished,
        )
    }

    fn handle_sign_in_finished(&mut self, result: Result<AuthCookies, String>) -> Task<AppMessage> {
        self.signin_cancel = None;
        match result {
            Ok(cookies) => {
                if let Err(err) = cookies.save_to_keyring() {
                    tracing::warn!("could not save cookies to OS keyring: {err}");
                }
                self.services
                    .client
                    .set_cookie_header(Some(cookies.raw_header));
                let _ = self.services.storage.clear_page_cache();
                self.page_cache_mem.clear();
                self.ui.account.signed_in = true;
                self.ui.modal = None;
                self.push_info_toast("Signed in to YouTube Music");

                let client = self.services.client.clone();
                Task::batch([
                    Task::perform(services::fetch_account(client), AppMessage::AccountLoaded),
                    self.refresh_current_route(true),
                ])
            }
            Err(err) => {
                let is_cancelled = err.to_ascii_lowercase().contains("cancel");
                if let Some(ModalKind::SignIn { busy, error, .. }) = self.ui.modal.as_mut() {
                    *busy = false;
                    *error = if is_cancelled { None } else { Some(err) };
                } else if !is_cancelled {
                    self.push_error_toast(format!("Sign-in failed: {err}"));
                }
                Task::none()
            }
        }
    }

    fn apply_lyrics_offset(&mut self, new_offset: f64) {
        self.ui.lyrics.offset_secs = new_offset;
        if let Some(vid) = self.ui.lyrics.video_id.as_deref() {
            let _ = self.services.storage.set_lyrics_offset(vid, new_offset);
        }
        let eff_pos = self.ui.effective_position();
        if let Some(lyrics) = self.ui.lyrics.lyrics.as_ref()
            && !lyrics.lines.is_empty()
        {
            let next_active = active_line_index(&lyrics.lines, eff_pos, new_offset);
            self.ui.lyrics.active_line = next_active;
        }
    }

    fn export_lyric_card_png(&mut self) -> Task<AppMessage> {
        let Some(lyrics) = self.ui.lyrics.lyrics.as_ref() else {
            return Task::none();
        };
        let selectable = extract_selectable_lyric_lines(lyrics);
        let mut selected_texts = Vec::new();
        for (idx, text_str) in &selectable {
            if self.ui.lyrics.card_selected_lines.contains(idx) {
                selected_texts.push(text_str.clone());
                if selected_texts.len() >= MAX_LYRIC_CARD_LINES {
                    break;
                }
            }
        }
        if selected_texts.is_empty() {
            self.push_error_toast("Select at least one lyric line to export.");
            return Task::none();
        }

        let (title, artist, art_bytes, default_file) = match self.ui.player.track.as_ref() {
            Some(track) => {
                let artist = track_display_artist(track);
                let bytes = self.resolve_track_artwork_bytes(track);
                let file_name = safe_filename(&track.title, &track.id, "png");
                (track.title.clone(), artist, bytes, file_name)
            }
            None => (
                "Untitled Track".to_owned(),
                "Unknown Artist".to_owned(),
                None,
                "lyric-card.png".to_owned(),
            ),
        };
        let glow = Palette::forced_dark(self.ui.track_seed).glow;
        self.ui.lyrics.card_exporting = true;

        Task::perform(
            async move {
                let handle = rfd::AsyncFileDialog::new()
                    .set_title("Export Lyric Card PNG")
                    .add_filter("PNG image", &["png"])
                    .set_file_name(&default_file)
                    .save_file()
                    .await;
                let Some(file) = handle else {
                    return Ok::<String, String>(String::new());
                };
                let joined = tokio::task::spawn_blocking(move || {
                    render_lyric_card_png(
                        &title,
                        &artist,
                        &selected_texts,
                        art_bytes.as_deref(),
                        glow,
                    )
                })
                .await;
                let png_bytes = match joined {
                    Ok(Ok(bytes)) => bytes,
                    Ok(Err(err)) => return Err(err),
                    Err(err) => return Err(format!("Lyric card renderer failed: {err}")),
                };
                if let Err(err) = file.write(&png_bytes).await {
                    return Err(format!("Could not save PNG: {err}"));
                }
                Ok(format!("Saved lyric card to {}", file.file_name()))
            },
            AppMessage::LyricCardSaved,
        )
    }

    fn resolve_track_artwork_bytes(&self, track: &Track) -> Option<Vec<u8>> {
        if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty()) {
            if let Some(bytes) = self.artwork_bytes_cache.get(local) {
                return Some(bytes.clone());
            }
            if let Ok(bytes) = std::fs::read(local) {
                return Some(bytes);
            }
        }
        for min_size in [600, 320, 240, 0] {
            if let Some(url) = best_thumbnail(&track.thumbnails, min_size)
                && let Some(bytes) = self.artwork_bytes_cache.get(url)
            {
                return Some(bytes.clone());
            }
        }
        track
            .thumbnails
            .iter()
            .rev()
            .find_map(|t| self.artwork_bytes_cache.get(&t.url).cloned())
    }

    fn download_current_collection(&mut self) -> Task<AppMessage> {
        if self.ui.config.downloads.offline_mode {
            self.push_error_toast("Turn off Offline mode to download collections.");
            return Task::none();
        }
        let Route::Browse { target } = self.ui.route.clone() else {
            return Task::none();
        };
        let req_opt = self.ui.current_page.as_ref().and_then(|page| {
            let tracks: Vec<DownloadTrackRequest> = page
                .sections
                .iter()
                .flat_map(|s| s.items.iter())
                .filter_map(download_track_request_from_item)
                .collect();
            if tracks.is_empty() {
                return None;
            }
            let header = page.header.as_ref();
            let title = header
                .map(|h| h.title.clone())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Collection".to_owned());
            let subtitle = header
                .and_then(|h| {
                    h.subtitle
                        .clone()
                        .or_else(|| h.by.first().map(|l| l.text.clone()))
                })
                .unwrap_or_default();
            Some(DownloadCollectionRequest {
                id: target.id.clone(),
                playlist_id: header.and_then(|h| h.playlist_id.clone()),
                kind: header
                    .map(|h| h.kind)
                    .or(target.kind)
                    .unwrap_or(ItemKind::Playlist),
                title,
                subtitle,
                thumb_url: header
                    .and_then(|h| best_thumbnail(&h.thumbs, 400))
                    .map(str::to_owned),
                tracks,
            })
        });
        let Some(req) = req_opt else {
            self.push_error_toast("No downloadable tracks found in this collection.");
            return Task::none();
        };
        let title = req.title.clone();
        match self.services.downloads.enqueue_collection(req) {
            Ok(()) => self.push_info_toast(format!("Downloading \"{title}\"")),
            Err(err) => self.push_error_toast(format!("Download failed: {err}")),
        }
        Task::none()
    }

    // -----------------------------------------------------------------------
    // Small Utility Helpers
    // -----------------------------------------------------------------------

    fn persist_config(&self) {
        if self.verify_dir.is_some() {
            return;
        }
        if let Err(err) = save_config(&self.services.paths, &self.ui.config) {
            tracing::warn!("failed to save config.toml: {err}");
        }
    }

    fn send_sound_settings(&self) {
        self.services
            .audio
            .send(AudioCommand::ApplySound(self.ui.config.sound.clone()));
    }

    fn sync_ab_loop(&mut self) {
        self.ui.sound.loop_a = self.ab_loop.a;
        self.ui.sound.loop_b = self.ab_loop.b;
        let bounds = self
            .ab_loop
            .bounds()
            .map(|(a_secs, b_secs)| LoopBounds { a_secs, b_secs });
        self.services.audio.send(AudioCommand::SetLoop(bounds));
    }

    fn restore_sleep_saved_volume(&mut self) {
        if let Some(saved) = self.sleep.cancel()
            && !self.ui.player.muted
        {
            self.ui.player.volume = saved;
            self.services.audio.send(AudioCommand::SetVolume(saved));
        }
    }

    fn sync_audio_spectrum_and_video(&self) {
        let want_spectrum = self.ui.stage.open || self.ui.sound.open;
        let want_video = (self.ui.stage.open && self.ui.stage.show_video)
            || (self.ui.show_inline_video
                && self.ui.config.appearance.panel_open
                && self.ui.config.appearance.panel_tab == PanelTab::Playing);
        self.services
            .audio
            .send(AudioCommand::SetSpectrumActive(want_spectrum));
        self.services
            .audio
            .send(AudioCommand::SetVideoActive(want_video));
    }

    fn wants_video_for_track(&self, track: &Track) -> bool {
        (track.video_type == VideoType::MusicVideo && self.ui.config.playback.show_video_by_default)
            || (self.ui.stage.open && self.ui.stage.show_video)
            || self.ui.show_inline_video
    }

    fn sync_queue_to_ui(&mut self) {
        self.ui.player.queue = self.queue.items.clone();
        self.ui.player.current_index = self.queue.current_index;
        self.ui.player.shuffle = self.queue.shuffle;
        self.ui.player.repeat = self.queue.repeat;
    }

    fn enrich_track_local(&self, track: &mut Track) {
        if track.local_path.is_none() {
            track.local_path = self
                .services
                .downloads
                .resolve_local_file(&track.id)
                .map(|p| p.to_string_lossy().into_owned());
        }
        if track.local_cover_path.is_none() {
            track.local_cover_path = self
                .services
                .downloads
                .resolve_local_cover(&track.id)
                .map(|p| p.to_string_lossy().into_owned());
        }
    }

    fn scoped_downloaded_tracks(&self, collection_id: Option<&str>) -> Vec<DownloadedTrack> {
        if let Some(cid) = collection_id
            && let Some(col) = self.ui.downloads.collections.get(cid)
        {
            return col
                .track_ids
                .iter()
                .filter_map(|vid| self.ui.downloads.tracks.get(vid).cloned())
                .collect();
        }
        let mut all: Vec<DownloadedTrack> = self.ui.downloads.tracks.values().cloned().collect();
        all.sort_by(|a, b| {
            b.added_at_ms
                .cmp(&a.added_at_ms)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.video_id.cmp(&b.video_id))
        });
        all
    }

    fn track_from_downloaded(&self, dl: &DownloadedTrack, collection_id: Option<&str>) -> Track {
        let local_path = self
            .services
            .downloads
            .resolve_local_file(&dl.video_id)
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| Some(dl.file.clone()));
        let local_cover_path = self
            .services
            .downloads
            .resolve_local_cover(&dl.video_id)
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| dl.cover.clone());
        let author = dl
            .artists
            .iter()
            .map(|a| a.text.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let thumbnails = local_cover_path
            .as_ref()
            .map(|p| {
                vec![Thumbnail {
                    url: p.clone(),
                    width: 320,
                    height: 320,
                }]
            })
            .unwrap_or_default();

        Track {
            id: dl.video_id.clone(),
            title: dl.title.clone(),
            author,
            artists: dl.artists.clone(),
            album: dl.album.clone(),
            channel_id: None,
            duration_seconds: dl.duration_seconds,
            thumbnails,
            like_status: self
                .ui
                .effective_like(&dl.video_id, LikeStatus::Indifferent),
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path,
            local_cover_path,
            playlist_id: collection_id.map(str::to_owned),
        }
    }

    fn require_signed_in_toast(&mut self, action: &str) -> bool {
        if self.ui.account.signed_in {
            return true;
        }
        self.push_action_toast(
            format!("Sign in to YouTube Music to {action}."),
            "Sign in",
            ToastActionKind::OpenSignIn,
        );
        false
    }

    fn push_info_toast(&mut self, message: impl Into<String>) {
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.wrapping_add(1).max(1);
        self.ui.toasts.push(Toast::info(id, message));
        self.toast_deadlines
            .insert(id, Instant::now() + TOAST_LIFETIME);
        self.trim_toasts();
    }

    fn push_error_toast(&mut self, message: impl Into<String>) {
        let msg = message.into();
        let deadline = Instant::now() + TOAST_LIFETIME + Duration::from_secs(2);
        if let Some(existing) = self
            .ui
            .toasts
            .iter()
            .find(|t| t.is_error && t.message == msg)
        {
            self.toast_deadlines.insert(existing.id, deadline);
            return;
        }
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.wrapping_add(1).max(1);
        self.ui.toasts.push(Toast::error(id, msg));
        self.toast_deadlines.insert(id, deadline);
        self.trim_toasts();
    }

    fn push_action_toast(
        &mut self,
        message: impl Into<String>,
        action_label: impl Into<String>,
        kind: ToastActionKind,
    ) {
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.wrapping_add(1).max(1);
        self.ui
            .toasts
            .push(Toast::info(id, message).with_action(action_label));
        self.toast_actions.insert(id, kind);
        self.toast_deadlines
            .insert(id, Instant::now() + TOAST_LIFETIME + Duration::from_secs(2));
        self.trim_toasts();
    }

    fn remove_toast(&mut self, id: u64) {
        self.ui.toasts.retain(|t| t.id != id);
        self.toast_actions.remove(&id);
        self.toast_deadlines.remove(&id);
    }

    fn trim_toasts(&mut self) {
        while self.ui.toasts.len() > 4 {
            let dropped = self.ui.toasts.remove(0);
            self.toast_actions.remove(&dropped.id);
            self.toast_deadlines.remove(&dropped.id);
        }
    }

    // -----------------------------------------------------------------------
    // Automated Visual Verification (--verify-screenshots <dir>)
    // -----------------------------------------------------------------------

    fn setup_verify_mode_fixtures(&mut self) {
        // 1. Synthesize 6 studio-inspired procedural 160x160 RGBA album covers into ImageCache
        type CoverSpec<'a> = (&'a str, [f32; 3], [f32; 3], [f32; 3]);
        let cover_specs: [CoverSpec<'_>; 6] = [
            // Moody warm ember & amber-coral studio sleeve (active playing track)
            (
                "verify://cover_1",
                [0.13, 0.08, 0.09],
                [0.66, 0.24, 0.18],
                [0.90, 0.55, 0.28],
            ),
            // Deep forest emerald & moss highlight
            (
                "verify://cover_2",
                [0.05, 0.16, 0.13],
                [0.12, 0.38, 0.29],
                [0.46, 0.68, 0.52],
            ),
            // Warm sun-baked terracotta & sandstone
            (
                "verify://cover_3",
                [0.38, 0.20, 0.13],
                [0.76, 0.42, 0.25],
                [0.90, 0.72, 0.50],
            ),
            // Atmospheric cobalt dusk & twilight blue
            (
                "verify://cover_4",
                [0.07, 0.11, 0.24],
                [0.18, 0.32, 0.58],
                [0.54, 0.66, 0.86],
            ),
            // Deep crimson velvet & rosewood
            (
                "verify://cover_5",
                [0.18, 0.05, 0.09],
                [0.56, 0.12, 0.20],
                [0.80, 0.36, 0.42],
            ),
            // Burnished golden ochre & smoked bronze
            (
                "verify://cover_6",
                [0.20, 0.14, 0.06],
                [0.66, 0.46, 0.15],
                [0.90, 0.74, 0.36],
            ),
        ];

        let mut primary_seed = Seed::DEFAULT;
        for (idx, (key, c0, c1, c2)) in cover_specs.iter().enumerate() {
            let rgba = generate_procedural_cover(160, 160, *c0, *c1, *c2, idx as f32 * 0.9);
            if idx == 0 {
                primary_seed = seed_from_rgba(&rgba, 160, 160);
            }
            self.ui
                .images
                .insert_rgba_with_ambient((*key).to_owned(), rgba, 160, 160);
        }

        // 2. Account, pins & appearance
        self.ui.config.appearance.scheme = AppearanceScheme::Dark;
        self.ui.config.appearance.colour_from_artwork = true;
        self.ui.config.appearance.panel_open = true;
        self.ui.config.appearance.panel_tab = PanelTab::Playing;
        self.ui.config.appearance.sidebar_slim = false;
        self.ui.config.downloads.offline_mode = false;
        self.ui.config.integrations.media_controls = true;
        self.ui.config.integrations.discord_presence = true;
        self.ui.config.integrations.lastfm_enabled = true;
        self.ui.config.integrations.lastfm_username = Some("alex_listens".to_owned());
        self.ui.integrations.lastfm_connected = true;

        self.ui.account = AccountInfo {
            signed_in: true,
            name: Some("Alex Rivera".to_owned()),
            handle: Some("@alexrivera".to_owned()),
            avatar: Some("verify://cover_5".to_owned()),
            premium: true,
        };

        self.ui.pins = vec![
            PinnedItem {
                id: "VLPL_late_night".to_owned(),
                kind: ItemKind::Playlist,
                title: "Late Night Synth".to_owned(),
                subtitle: "Playlist · 42 songs".to_owned(),
                thumb: Some("verify://cover_1".to_owned()),
                browse: BrowseTarget {
                    id: "VLPL_late_night".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Playlist),
                },
                playlist_id: Some("PL_late_night".to_owned()),
            },
            PinnedItem {
                id: "MPREb_neon_reflections".to_owned(),
                kind: ItemKind::Album,
                title: "Neon Reflections".to_owned(),
                subtitle: "Aurora Signal".to_owned(),
                thumb: Some("verify://cover_2".to_owned()),
                browse: BrowseTarget {
                    id: "MPREb_neon_reflections".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                },
                playlist_id: None,
            },
            PinnedItem {
                id: "UC_solar_drift".to_owned(),
                kind: ItemKind::Artist,
                title: "Solar Drift".to_owned(),
                subtitle: "Artist".to_owned(),
                thumb: Some("verify://cover_3".to_owned()),
                browse: BrowseTarget {
                    id: "UC_solar_drift".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                },
                playlist_id: None,
            },
        ];

        self.ui.sidebar_library.playlists = vec![
            Item {
                key: "lib_liked".to_owned(),
                kind: ItemKind::Playlist,
                title: "Liked Music".to_owned(),
                artists: Vec::new(),
                album: None,
                details: vec![Link {
                    text: "Auto playlist".to_owned(),
                    browse: None,
                }],
                thumbs: Vec::new(),
                duration: None,
                plays: None,
                explicit: false,
                unavailable: false,
                video_id: None,
                playlist_id: Some("LM".to_owned()),
                set_video_id: None,
                play: None,
                shuffle: None,
                radio: None,
                browse: Some(BrowseTarget {
                    id: "VLLM".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Playlist),
                }),
                like_status: None,
                in_library: Some(true),
                library_tokens: None,
            },
            Item {
                key: "lib_recap_2026".to_owned(),
                kind: ItemKind::Playlist,
                title: "2026 Recap".to_owned(),
                artists: Vec::new(),
                album: None,
                details: vec![Link {
                    text: "100 tracks".to_owned(),
                    browse: None,
                }],
                thumbs: vec![Thumbnail {
                    url: "verify://cover_4".to_owned(),
                    width: 160,
                    height: 160,
                }],
                duration: None,
                plays: None,
                explicit: false,
                unavailable: false,
                video_id: None,
                playlist_id: Some("PL_recap_2026".to_owned()),
                set_video_id: None,
                play: None,
                shuffle: None,
                radio: None,
                browse: Some(BrowseTarget {
                    id: "VLPL_recap_2026".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Playlist),
                }),
                like_status: None,
                in_library: Some(true),
                library_tokens: None,
            },
        ];

        // 3. Active playing track + queue + live 48-band spectrum + synced lyrics
        let sample_tracks = build_verify_tracks();
        let active_track = sample_tracks[0].clone();
        let queue_items: Vec<QueueItem> = sample_tracks
            .iter()
            .cloned()
            .map(|track| QueueItem {
                track,
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            })
            .collect();
        self.queue.set_queue(
            queue_items.clone(),
            Some(0),
            Some("PL_late_night".to_owned()),
        );

        self.ui.player.track = Some(active_track.clone());
        self.ui.player.playlist_id = Some("PL_late_night".to_owned());
        self.ui.player.state = PlaybackState::Playing;
        self.ui.player.position_secs = 94.0;
        self.ui.player.duration_secs = 238.0;
        self.ui.player.volume = 0.78;
        self.ui.player.muted = false;
        self.ui.player.shuffle = false;
        self.ui.player.repeat = RepeatMode::All;
        self.ui.player.queue = queue_items;
        self.ui.player.current_index = Some(0);
        self.ui.player.is_local = false;
        self.ui.player.stream_codec = Some("Opus".to_owned());
        self.ui.player.stream_bitrate_kbps = Some(256);

        let mut bands = [0.0_f32; LEVEL_BANDS];
        for (i, slot) in bands.iter_mut().enumerate() {
            let x = i as f32 / (LEVEL_BANDS as f32 - 1.0);
            let envelope = (1.0 - x * 0.55) * (0.55 + 0.45 * (x * 11.5).sin().abs());
            let bass_bump = (-((x - 0.14) * 7.5).powi(2)).exp() * 0.42;
            let mid_peak = (-((x - 0.48) * 6.0).powi(2)).exp() * 0.25;
            *slot = (envelope * 0.62 + bass_bump + mid_peak).clamp(0.08, 0.96);
        }
        self.ui.spectrum = SpectrumFrame {
            bands,
            kick: 0.64,
            rms: 0.52,
        };

        let lyric_lines = vec![
            LyricLine {
                start_secs: 14.0,
                end_secs: 28.0,
                text: "City lights dissolve into the silver rain".into(),
            },
            LyricLine {
                start_secs: 28.0,
                end_secs: 42.0,
                text: "Static humming softly through the windowpane".into(),
            },
            LyricLine {
                start_secs: 42.0,
                end_secs: 56.0,
                text: "Every distant echo carries back your name".into(),
            },
            LyricLine {
                start_secs: 56.0,
                end_secs: 72.0,
                text: "Drifting past the skyline on a midnight train".into(),
            },
            LyricLine {
                start_secs: 72.0,
                end_secs: 86.0,
                text: "Hold the fading signal till the morning breaks".into(),
            },
            LyricLine {
                start_secs: 86.0,
                end_secs: 104.0,
                text: "Neon reflections dancing across the open bay".into(),
            },
            LyricLine {
                start_secs: 104.0,
                end_secs: 120.0,
                text: "Turning every shadow into shades of violet light".into(),
            },
            LyricLine {
                start_secs: 120.0,
                end_secs: 138.0,
                text: "We keep the rhythm spinning through the quiet night".into(),
            },
            LyricLine {
                start_secs: 138.0,
                end_secs: 156.0,
                text: "Analog horizons glowing warm and bright".into(),
            },
            LyricLine {
                start_secs: 156.0,
                end_secs: 176.0,
                text: "Chasing golden frequencies beyond the tide".into(),
            },
        ];
        self.ui.lyrics = ytmusic_ui::LyricsState {
            video_id: Some(active_track.id),
            loading: false,
            lyrics: Some(Lyrics {
                lines: lyric_lines,
                plain: None,
                source: Some("YouTube Music".to_owned()),
                borrowed: false,
                unsure: false,
            }),
            offset_secs: 0.0,
            active_line: Some(5),
            ..ytmusic_ui::LyricsState::default()
        };

        // 4. Sound Panel DSP curve + A-B loop + Sleep timer
        self.ui.config.sound.equaliser = true;
        self.ui.config.sound.even_loudness = true;
        self.ui.config.sound.gains = [3.5, 4.5, 2.5, 0.5, -1.0, 0.5, 2.0, 3.5, 4.0, 2.5];
        self.ui.config.sound.speed = 1.0;
        self.ui.config.sound.keep_pitch = true;
        self.ui.config.sound.ratio_volume = true;
        self.ui.sound.presets = builtin_eq_presets();
        self.ui.sound.loop_a = Some(48.0);
        self.ui.sound.loop_b = Some(124.0);
        self.ui.sound.sleep_label = Some("30 min".to_owned());

        // 5. Home page catalog fixtures
        self.ui.current_page = Some(build_verify_home_page());

        // 6. Listening Stats (12-month bar chart + podcasts + Top Tracks/Artists/Albums)
        self.ui.listening.range = StatsRange::Year;
        self.ui.listening.include_podcasts = true;
        self.ui.listening.loading = false;
        self.ui.listening.summary = build_verify_listening_summary();

        // 7. Downloads (2 albums + 4 tracks + active progress bar)
        self.ui.downloads = build_verify_downloads_snapshot();

        // 8. Vivid adaptive palette, blurred Ambient textures & Stage flow grid
        self.ui.track_seed = primary_seed;
        self.ui.current_ambient_url = Some("verify://cover_1".to_owned());
        self.ui.page_ambient_url = Some("verify://cover_1".to_owned());
        let dark_glow = Palette::forced_dark(primary_seed).glow;
        let glow_arr = [
            color_to_f32(dark_glow[0]),
            color_to_f32(dark_glow[1]),
            color_to_f32(dark_glow[2]),
        ];
        self.ui.stage.prev_glow = glow_arr;
        self.ui.stage.target_glow = glow_arr;
        self.ui.stage.prev_flow_grid = self.ui.images.flow_grid("verify://cover_1").copied();
        self.ui.stage.target_flow_grid = self.ui.stage.prev_flow_grid;
        self.ui.stage.glow_blend = 1.0;
        self.ui.stage.vinyl_angle_rad = 0.72;
        self.ui.stage.show_lyrics = true;
        self.ui.stage.vinyl_mode = true;
        self.ui.stage.resting = false;
        self.ui.anim_time = 14.2;
        self.rebuild_palette();
    }

    fn handle_verify_step(&mut self, step: usize) -> Task<AppMessage> {
        let capture_name = match step {
            0 => "01_home_dark.png",
            1 => "02_home_light.png",
            2 => "03_stage_vinyl_lyrics.png",
            3 => "04_sound_panel.png",
            4 => "05_listening_stats.png",
            5 => "06_downloads.png",
            6 => "07_settings.png",
            7 => "08_miniplayer.png",
            _ => return self.begin_shutdown(),
        };

        let target_win = if step == 7 {
            self.mini_window
        } else {
            self.main_window
        };

        let Some(win_id) = target_win else {
            tracing::warn!("verify step {step} missing target window; finishing");
            return self.begin_shutdown();
        };

        let name = capture_name.to_owned();
        window::screenshot(win_id).map(move |screenshot| AppMessage::ScreenshotCaptured {
            name: name.clone(),
            screenshot,
        })
    }

    fn handle_screenshot_captured(
        &mut self,
        name: String,
        screenshot: window::Screenshot,
    ) -> Task<AppMessage> {
        let Some(dir) = self.verify_dir.clone() else {
            return Task::none();
        };

        let out_path = dir.join(&name);
        if let Err(err) = image::save_buffer(
            &out_path,
            &screenshot.rgba,
            screenshot.size.width,
            screenshot.size.height,
            image::ExtendedColorType::Rgba8,
        ) {
            tracing::error!(
                "failed to save verification screenshot {}: {err}",
                out_path.display()
            );
        } else {
            tracing::info!(
                "saved verification screenshot {} ({}x{})",
                out_path.display(),
                screenshot.size.width,
                screenshot.size.height
            );
        }

        // Transition UI to the next verification state and schedule capture after 250ms render settle
        match name.as_str() {
            "01_home_dark.png" => {
                // Step 1: Home in Light Mode
                self.ui.config.appearance.scheme = AppearanceScheme::Light;
                self.ui.stage.open = false;
                self.ui.sound.open = false;
                self.ui.route = Route::Home;
                self.rebuild_palette();
                schedule_verify_step(1, 250)
            }
            "02_home_light.png" => {
                // Step 2: Fullscreen Stage with FlowShader + spinning Vinyl RecordPlayer + synced Lyrics
                self.ui.config.appearance.scheme = AppearanceScheme::Dark;
                self.ui.stage.open = true;
                self.ui.stage.vinyl_mode = true;
                self.ui.stage.show_lyrics = true;
                self.ui.stage.show_video = false;
                self.ui.stage.show_queue_drawer = false;
                self.ui.stage.resting = false;
                self.rebuild_palette();
                schedule_verify_step(2, 250)
            }
            "03_stage_vinyl_lyrics.png" => {
                // Step 3: Floating SoundPanel over Dark Mode
                self.ui.stage.open = false;
                self.ui.sound.open = true;
                self.ui.route = Route::Home;
                self.rebuild_palette();
                schedule_verify_step(3, 250)
            }
            "04_sound_panel.png" => {
                // Step 4: Listening Stats with 12-month BarChart + Include podcasts toggle
                self.ui.sound.open = false;
                self.ui.route = Route::Listening;
                Task::batch([
                    operation::scroll_to(
                        widget::Id::new(MAIN_SCROLLABLE_ID),
                        AbsoluteOffset {
                            x: Some(0.0_f32),
                            y: Some(0.0_f32),
                        },
                    ),
                    schedule_verify_step(4, 250),
                ])
            }
            "05_listening_stats.png" => {
                // Step 5: Downloads view with Offline Mode toggle, Albums grid & TrackTable
                self.ui.route = Route::Downloads {
                    collection_id: None,
                };
                self.ui.config.downloads.offline_mode = true;
                Task::batch([
                    operation::scroll_to(
                        widget::Id::new(MAIN_SCROLLABLE_ID),
                        AbsoluteOffset {
                            x: Some(0.0_f32),
                            y: Some(0.0_f32),
                        },
                    ),
                    schedule_verify_step(5, 250),
                ])
            }
            "06_downloads.png" => {
                // Step 6: Settings General view
                self.ui.config.downloads.offline_mode = false;
                self.ui.route = Route::Settings {
                    tab: SettingsTab::General,
                };
                Task::batch([
                    operation::scroll_to(
                        widget::Id::new(MAIN_SCROLLABLE_ID),
                        AbsoluteOffset {
                            x: Some(0.0_f32),
                            y: Some(0.0_f32),
                        },
                    ),
                    schedule_verify_step(6, 250),
                ])
            }
            "07_settings.png" => {
                // Step 7: Open Floating Miniplayer window (WindowOpened triggers VerifyStep(7))
                self.ui.config.window.mini_width = 340.0;
                self.ui.config.window.mini_height = 380.0;
                self.ui.miniplayer_size = (340.0, 380.0);
                self.toggle_miniplayer()
            }
            _ => self.begin_shutdown(),
        }
    }
}

// ---------------------------------------------------------------------------
// Free Helpers & Procedural Artwork / Icon Generators
// ---------------------------------------------------------------------------

fn batch_tasks(mut tasks: Vec<Task<AppMessage>>) -> Task<AppMessage> {
    match tasks.len() {
        0 => Task::none(),
        1 => tasks.remove(0),
        _ => Task::batch(tasks),
    }
}

fn schedule_verify_step(step: usize, delay_ms: u64) -> Task<AppMessage> {
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        },
        move |()| AppMessage::VerifyStep(step),
    )
}

fn track_display_artist(track: &Track) -> String {
    let names: Vec<&str> = track
        .artists
        .iter()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !names.is_empty() {
        names.join(", ")
    } else {
        track.author.trim().to_owned()
    }
}

fn non_empty_trimmed(val: String) -> Option<String> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn set_hotkey_slot(
    hotkeys: &mut ytmusic_core::HotkeysSettings,
    slot: HotkeySlot,
    value: Option<String>,
) {
    match slot {
        HotkeySlot::PlayPause => hotkeys.play_pause = value,
        HotkeySlot::Next => hotkeys.next = value,
        HotkeySlot::Previous => hotkeys.previous = value,
        HotkeySlot::VolumeUp => hotkeys.volume_up = value,
        HotkeySlot::VolumeDown => hotkeys.volume_down = value,
        HotkeySlot::Mute => hotkeys.mute = value,
        HotkeySlot::Like => hotkeys.like = value,
        HotkeySlot::Dislike => hotkeys.dislike = value,
    }
}

fn current_entropy_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    nanos ^ 0xA076_1D64_78BD_642F
}

fn download_track_request_from_item(item: &Item) -> Option<DownloadTrackRequest> {
    if item.unavailable || !item.kind.is_playable_track() {
        return None;
    }
    let video_id = item
        .video_id
        .clone()
        .or_else(|| item.play.as_ref().and_then(|ep| ep.video_id.clone()))
        .filter(|id| !id.trim().is_empty())?;
    let duration_seconds = item
        .duration
        .as_deref()
        .map(parse_duration_str)
        .unwrap_or(0);
    let duration_text = item
        .duration
        .clone()
        .unwrap_or_else(|| clock(f64::from(duration_seconds)));
    Some(DownloadTrackRequest {
        video_id,
        title: item.title.clone(),
        artists: item.artists.clone(),
        album: item.album.clone(),
        duration_seconds,
        duration_text,
        thumb_url: best_thumbnail(&item.thumbs, 320).map(str::to_owned),
    })
}

fn extract_selectable_lyric_lines(lyrics: &Lyrics) -> Vec<(usize, String)> {
    if !lyrics.lines.is_empty() {
        return lyrics
            .lines
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| {
                let clean = line.text.trim();
                (!clean.is_empty()).then(|| (idx, clean.to_owned()))
            })
            .collect();
    }
    lyrics
        .plain
        .as_deref()
        .map(|plain| {
            plain
                .lines()
                .enumerate()
                .filter_map(|(idx, line)| {
                    let clean = line.trim();
                    (!clean.is_empty()).then(|| (idx, clean.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Returns platform-specific window settings, setting the Linux Wayland
/// `application_id` to `"ytmusic"` so desktop shells pair windows with `ytmusic.desktop`.
fn platform_window_settings() -> window::settings::PlatformSpecific {
    #[cfg(target_os = "linux")]
    {
        window::settings::PlatformSpecific {
            application_id: "ytmusic".to_string(),
            ..Default::default()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        window::settings::PlatformSpecific::default()
    }
}

/// Programmatically generates a crisp 64×64 RGBA coral-red vinyl/play app icon.
fn create_app_icon() -> Option<window::Icon> {
    const SIZE: u32 = 64;
    let mut rgba = vec![0_u8; (SIZE * SIZE * 4) as usize];
    let center = 31.5_f32;
    let outer_r = 29.5_f32;

    // Optically centered play triangle vertices
    let ax = 25.0_f32;
    let ay = 20.0_f32;
    let bx = 25.0_f32;
    let by = 43.0_f32;
    let cx = 44.5_f32;
    let cy = 31.5_f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dx = px - center;
            let dy = py - center;
            let dist = (dx * dx + dy * dy).sqrt();

            let disc_cov = (outer_r + 0.7 - dist).clamp(0.0, 1.0);
            if disc_cov <= 0.0 {
                continue;
            }

            // Warm coral-red radial gradient with subtle vinyl grooves
            let grad_t = ((px / 64.0) * 0.45 + (py / 64.0) * 0.55).clamp(0.0, 1.0);
            let mut r = 255.0 * (1.0 - grad_t) + 216.0 * grad_t;
            let mut g = 68.0 * (1.0 - grad_t) + 28.0 * grad_t;
            let mut b = 86.0 * (1.0 - grad_t) + 54.0 * grad_t;

            // Subtle vinyl concentric groove highlights
            for groove_r in [19.0_f32, 22.8, 26.2] {
                let gd = (dist - groove_r).abs();
                if gd < 0.75 {
                    let groove_factor = (1.0 - gd / 0.75) * 0.14;
                    r *= 1.0 - groove_factor;
                    g *= 1.0 - groove_factor;
                    b *= 1.0 - groove_factor;
                }
            }

            // Crisp soft outer rim highlight
            let rim = (1.0 - ((dist - (outer_r - 1.2)).abs() / 1.4).min(1.0)) * 0.16;
            r = (r + 255.0 * rim).min(255.0);
            g = (g + 255.0 * rim).min(255.0);
            b = (b + 255.0 * rim).min(255.0);

            // Signed distance to play triangle for smooth anti-aliased white icon
            let tri_sdf = sd_triangle(px, py, ax, ay, bx, by, cx, cy);
            let tri_cov = (0.65 - tri_sdf).clamp(0.0, 1.0);

            let out_r = r * (1.0 - tri_cov) + 255.0 * tri_cov;
            let out_g = g * (1.0 - tri_cov) + 255.0 * tri_cov;
            let out_b = b * (1.0 - tri_cov) + 255.0 * tri_cov;

            let idx = ((y * SIZE + x) * 4) as usize;
            rgba[idx] = out_r.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = out_g.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = out_b.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (disc_cov * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    window::icon::from_rgba(rgba, SIZE, SIZE).ok()
}

#[allow(clippy::too_many_arguments)]
fn sd_triangle(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> f32 {
    let e0x = bx - ax;
    let e0y = by - ay;
    let e1x = cx - bx;
    let e1y = cy - by;
    let e2x = ax - cx;
    let e2y = ay - cy;

    let v0x = px - ax;
    let v0y = py - ay;
    let v1x = px - bx;
    let v1y = py - by;
    let v2x = px - cx;
    let v2y = py - cy;

    let t0 = ((v0x * e0x + v0y * e0y) / (e0x * e0x + e0y * e0y)).clamp(0.0, 1.0);
    let pq0x = v0x - e0x * t0;
    let pq0y = v0y - e0y * t0;

    let t1 = ((v1x * e1x + v1y * e1y) / (e1x * e1x + e1y * e1y)).clamp(0.0, 1.0);
    let pq1x = v1x - e1x * t1;
    let pq1y = v1y - e1y * t1;

    let t2 = ((v2x * e2x + v2y * e2y) / (e2x * e2x + e2y * e2y)).clamp(0.0, 1.0);
    let pq2x = v2x - e2x * t2;
    let pq2y = v2y - e2y * t2;

    let s = (e0x * e2y - e0y * e2x).signum();
    let d0_sq = pq0x * pq0x + pq0y * pq0y;
    let d1_sq = pq1x * pq1x + pq1y * pq1y;
    let d2_sq = pq2x * pq2x + pq2y * pq2y;

    let c0 = s * (v0x * e0y - v0y * e0x);
    let c1 = s * (v1x * e1y - v1y * e1x);
    let c2 = s * (v2x * e2y - v2y * e2x);

    let min_d_sq = d0_sq.min(d1_sq).min(d2_sq);
    let min_c = c0.min(c1).min(c2);
    -min_d_sq.sqrt() * min_c.signum()
}

fn generate_procedural_cover(
    width: u32,
    height: u32,
    c0: [f32; 3],
    c1: [f32; 3],
    c2: [f32; 3],
    phase: f32,
) -> Vec<u8> {
    let mut out = vec![0_u8; (width * height * 4) as usize];
    let w_f = (width - 1).max(1) as f32;
    let h_f = (height - 1).max(1) as f32;

    for y in 0..height {
        let ny = y as f32 / h_f;
        for x in 0..width {
            let nx = x as f32 / w_f;
            let diag = (0.55 * nx + 0.45 * ny).clamp(0.0, 1.0);

            // Smooth diagonal base gradient
            let mut r = c0[0] * (1.0 - diag) + c1[0] * diag;
            let mut g = c0[1] * (1.0 - diag) + c1[1] * diag;
            let mut b = c0[2] * (1.0 - diag) + c1[2] * diag;

            // Luminous abstract orb accent
            let ox = 0.34 + 0.16 * phase.sin();
            let oy = 0.36 + 0.14 * phase.cos();
            let od = ((nx - ox).powi(2) + (ny - oy).powi(2)).sqrt();
            let orb = (-od * od * 9.0).exp() * 0.65;
            r = r * (1.0 - orb) + c2[0] * orb;
            g = g * (1.0 - orb) + c2[1] * orb;
            b = b * (1.0 - orb) + c2[2] * orb;

            // Crisp geometric ring motif reminiscent of modern album sleeves
            let cd = ((nx - 0.5).powi(2) + (ny - 0.5).powi(2)).sqrt();
            let ring = (1.0 - ((cd - 0.28).abs() / 0.022).min(1.0)) * 0.30;
            r = (r + ring).clamp(0.0, 1.0);
            g = (g + ring).clamp(0.0, 1.0);
            b = (b + ring).clamp(0.0, 1.0);

            let idx = ((y * width + x) * 4) as usize;
            out[idx] = (r * 255.0).round() as u8;
            out[idx + 1] = (g * 255.0).round() as u8;
            out[idx + 2] = (b * 255.0).round() as u8;
            out[idx + 3] = 255;
        }
    }
    out
}

fn verify_thumb(url: &str) -> Vec<Thumbnail> {
    vec![Thumbnail {
        url: url.to_owned(),
        width: 320,
        height: 320,
    }]
}

fn build_verify_tracks() -> Vec<Track> {
    let entries = [
        (
            "ver_t1",
            "Midnight Horizon",
            "Aurora Signal",
            "Neon Reflections",
            238,
            "verify://cover_1",
            LikeStatus::Like,
        ),
        (
            "ver_t2",
            "Velvet Echoes",
            "Solar Drift",
            "Golden Hours",
            214,
            "verify://cover_2",
            LikeStatus::Indifferent,
        ),
        (
            "ver_t3",
            "Glass Architecture",
            "Kestrel Wave",
            "Tidal Circuits",
            252,
            "verify://cover_3",
            LikeStatus::Like,
        ),
        (
            "ver_t4",
            "Crimson Polaroid",
            "Lumen Park",
            "Afterglow Sessions",
            197,
            "verify://cover_4",
            LikeStatus::Indifferent,
        ),
        (
            "ver_t5",
            "Coastline Telemetry",
            "Deep Current",
            "Pacific Nocturne",
            268,
            "verify://cover_5",
            LikeStatus::Like,
        ),
    ];

    entries
        .into_iter()
        .map(|(id, title, artist, album, dur, cover, like)| Track {
            id: id.to_owned(),
            title: title.to_owned(),
            author: artist.to_owned(),
            artists: vec![Link {
                text: artist.to_owned(),
                browse: Some(BrowseTarget {
                    id: format!("UC_{id}"),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: album.to_owned(),
                browse: Some(BrowseTarget {
                    id: format!("MPREb_{id}"),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            channel_id: Some(format!("UC_{id}")),
            duration_seconds: dur,
            thumbnails: verify_thumb(cover),
            like_status: like,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: Some("PL_late_night".to_owned()),
        })
        .collect()
}

fn build_verify_home_page() -> Page {
    let chips = [
        ("Energize", false),
        ("Focus", true),
        ("Workout", false),
        ("Relax", false),
        ("Commute", false),
        ("Feel good", false),
    ]
    .into_iter()
    .map(|(text, selected)| Chip {
        text: text.to_owned(),
        selected,
        browse: BrowseTarget {
            id: "FEmusic_home".to_owned(),
            params: Some(text.to_lowercase()),
            kind: None,
        },
    })
    .collect();

    let quick_picks: Vec<Item> = [
        (
            "ver_t1",
            "Midnight Horizon",
            "Aurora Signal",
            "Neon Reflections",
            "3:58",
            "verify://cover_1",
            LikeStatus::Like,
        ),
        (
            "ver_t2",
            "Velvet Echoes",
            "Solar Drift",
            "Golden Hours",
            "3:34",
            "verify://cover_2",
            LikeStatus::Indifferent,
        ),
        (
            "ver_t3",
            "Glass Architecture",
            "Kestrel Wave",
            "Tidal Circuits",
            "4:12",
            "verify://cover_3",
            LikeStatus::Like,
        ),
        (
            "ver_t4",
            "Crimson Polaroid",
            "Lumen Park",
            "Afterglow Sessions",
            "3:17",
            "verify://cover_4",
            LikeStatus::Indifferent,
        ),
        (
            "ver_t5",
            "Coastline Telemetry",
            "Deep Current",
            "Pacific Nocturne",
            "4:28",
            "verify://cover_5",
            LikeStatus::Like,
        ),
        (
            "ver_t6",
            "Amber Frequencies",
            "Vesper Club",
            "Studio Tape IV",
            "3:49",
            "verify://cover_6",
            LikeStatus::Indifferent,
        ),
    ]
    .into_iter()
    .map(|(id, title, artist, album, dur, cover, like)| Item {
        key: id.to_owned(),
        kind: ItemKind::Song,
        title: title.to_owned(),
        artists: vec![Link {
            text: artist.to_owned(),
            browse: None,
        }],
        album: Some(Link {
            text: album.to_owned(),
            browse: None,
        }),
        details: Vec::new(),
        thumbs: verify_thumb(cover),
        duration: Some(dur.to_owned()),
        plays: Some("4.2M plays".to_owned()),
        explicit: false,
        unavailable: false,
        video_id: Some(id.to_owned()),
        playlist_id: Some("PL_late_night".to_owned()),
        set_video_id: None,
        play: Some(WatchEndpoint {
            video_id: Some(id.to_owned()),
            playlist_id: Some("PL_late_night".to_owned()),
            params: None,
            index: None,
        }),
        shuffle: None,
        radio: None,
        browse: None,
        like_status: Some(like),
        in_library: Some(true),
        library_tokens: None,
    })
    .collect();

    let album_cards: Vec<Item> = [
        (
            "MPREb_1",
            "Neon Reflections",
            "Aurora Signal · 2026",
            "verify://cover_1",
            ItemKind::Album,
        ),
        (
            "MPREb_2",
            "Golden Hours",
            "Solar Drift · 2025",
            "verify://cover_2",
            ItemKind::Album,
        ),
        (
            "MPREb_3",
            "Tidal Circuits",
            "Kestrel Wave · 2026",
            "verify://cover_3",
            ItemKind::Album,
        ),
        (
            "MPREb_4",
            "Afterglow Sessions",
            "Lumen Park · 2025",
            "verify://cover_4",
            ItemKind::Album,
        ),
        (
            "MPREb_5",
            "Pacific Nocturne",
            "Deep Current · 2026",
            "verify://cover_5",
            ItemKind::Album,
        ),
        (
            "MPREb_6",
            "Studio Tape IV",
            "Vesper Club · 2025",
            "verify://cover_6",
            ItemKind::Album,
        ),
    ]
    .into_iter()
    .map(|(id, title, sub, cover, kind)| Item {
        key: id.to_owned(),
        kind,
        title: title.to_owned(),
        artists: vec![Link {
            text: sub.to_owned(),
            browse: None,
        }],
        album: None,
        details: Vec::new(),
        thumbs: verify_thumb(cover),
        duration: None,
        plays: None,
        explicit: false,
        unavailable: false,
        video_id: None,
        playlist_id: None,
        set_video_id: None,
        play: None,
        shuffle: None,
        radio: None,
        browse: Some(BrowseTarget {
            id: id.to_owned(),
            params: None,
            kind: Some(kind),
        }),
        like_status: None,
        in_library: Some(true),
        library_tokens: None,
    })
    .collect();

    let playlist_cards: Vec<Item> = [
        (
            "VLPL_1",
            "Late Night Synth",
            "Curated · 42 tracks",
            "verify://cover_6",
        ),
        (
            "VLPL_2",
            "Deep Focus Flow",
            "Instrumental · 58 tracks",
            "verify://cover_5",
        ),
        (
            "VLPL_3",
            "Coastal Drive",
            "Indie Electronic · 36 tracks",
            "verify://cover_3",
        ),
        (
            "VLPL_4",
            "Warm Analog Vinyl",
            "Lo-Fi & Soul · 44 tracks",
            "verify://cover_2",
        ),
        (
            "VLPL_5",
            "After Hours Radio",
            "Personal Mix · 50 tracks",
            "verify://cover_4",
        ),
    ]
    .into_iter()
    .map(|(id, title, sub, cover)| Item {
        key: id.to_owned(),
        kind: ItemKind::Playlist,
        title: title.to_owned(),
        artists: vec![Link {
            text: sub.to_owned(),
            browse: None,
        }],
        album: None,
        details: Vec::new(),
        thumbs: verify_thumb(cover),
        duration: None,
        plays: None,
        explicit: false,
        unavailable: false,
        video_id: None,
        playlist_id: Some(id.to_owned()),
        set_video_id: None,
        play: None,
        shuffle: None,
        radio: None,
        browse: Some(BrowseTarget {
            id: id.to_owned(),
            params: None,
            kind: Some(ItemKind::Playlist),
        }),
        like_status: None,
        in_library: None,
        library_tokens: None,
    })
    .collect();

    Page {
        header: None,
        chips,
        sections: vec![
            Section {
                key: "quick_picks".to_owned(),
                title: Some("Quick picks".to_owned()),
                strapline: Some("START RADIO FROM A SONG".to_owned()),
                text: None,
                layout: SectionLayout::Tracks,
                items: quick_picks,
                more: None,
                continuation: None,
            },
            Section {
                key: "listen_again".to_owned(),
                title: Some("Listen again".to_owned()),
                strapline: None,
                text: None,
                layout: SectionLayout::Cards,
                items: album_cards,
                more: None,
                continuation: None,
            },
            Section {
                key: "mixed_for_you".to_owned(),
                title: Some("Mixed for you".to_owned()),
                strapline: None,
                text: None,
                layout: SectionLayout::Cards,
                items: playlist_cards,
                more: None,
                continuation: None,
            },
        ],
        continuation: None,
    }
}

fn build_verify_listening_summary() -> ListeningSummary {
    let monthly: [(&str, &str, u64); 12] = [
        ("2026-01", "Jan", 11_400),
        ("2026-02", "Feb", 9_800),
        ("2026-03", "Mar", 14_200),
        ("2026-04", "Apr", 12_900),
        ("2026-05", "May", 16_500),
        ("2026-06", "Jun", 13_800),
        ("2026-07", "Jul", 18_400),
        ("2026-08", "Aug", 15_100),
        ("2026-09", "Sep", 11_900),
        ("2026-10", "Oct", 14_600),
        ("2026-11", "Nov", 17_200),
        ("2026-12", "Dec", 19_800),
    ];

    let total_seconds: u64 = monthly.iter().map(|(_, _, s)| *s).sum();
    let bars = monthly
        .into_iter()
        .map(|(k, label, seconds)| BarPoint {
            key: k.to_owned(),
            label: label.to_owned(),
            tooltip: format!("{label} 2026 · {}", ytmusic_core::duration_text(seconds)),
            seconds,
        })
        .collect();

    let top_tracks = vec![
        RankedItem {
            key: "ver_t1".into(),
            title: "Midnight Horizon".into(),
            subtitle: "Aurora Signal".into(),
            thumb: Some("verify://cover_1".into()),
            plays: 64,
            seconds: 15_232,
            video_id: Some("ver_t1".into()),
            browse: None,
            artists: vec![Link {
                text: "Aurora Signal".into(),
                browse: None,
            }],
            album: Some(Link {
                text: "Neon Reflections".into(),
                browse: None,
            }),
        },
        RankedItem {
            key: "ver_t3".into(),
            title: "Glass Architecture".into(),
            subtitle: "Kestrel Wave".into(),
            thumb: Some("verify://cover_3".into()),
            plays: 51,
            seconds: 12_852,
            video_id: Some("ver_t3".into()),
            browse: None,
            artists: vec![Link {
                text: "Kestrel Wave".into(),
                browse: None,
            }],
            album: Some(Link {
                text: "Tidal Circuits".into(),
                browse: None,
            }),
        },
        RankedItem {
            key: "ver_t2".into(),
            title: "Velvet Echoes".into(),
            subtitle: "Solar Drift".into(),
            thumb: Some("verify://cover_2".into()),
            plays: 43,
            seconds: 9_202,
            video_id: Some("ver_t2".into()),
            browse: None,
            artists: vec![Link {
                text: "Solar Drift".into(),
                browse: None,
            }],
            album: Some(Link {
                text: "Golden Hours".into(),
                browse: None,
            }),
        },
        RankedItem {
            key: "ver_t5".into(),
            title: "Coastline Telemetry".into(),
            subtitle: "Deep Current".into(),
            thumb: Some("verify://cover_5".into()),
            plays: 37,
            seconds: 9_916,
            video_id: Some("ver_t5".into()),
            browse: None,
            artists: vec![Link {
                text: "Deep Current".into(),
                browse: None,
            }],
            album: Some(Link {
                text: "Pacific Nocturne".into(),
                browse: None,
            }),
        },
    ];

    let top_artists = vec![
        RankedItem {
            key: "art_1".into(),
            title: "Aurora Signal".into(),
            subtitle: "148 plays".into(),
            thumb: Some("verify://cover_1".into()),
            plays: 148,
            seconds: 34_200,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "UC_aurora".into(),
                params: None,
                kind: Some(ItemKind::Artist),
            }),
            artists: Vec::new(),
            album: None,
        },
        RankedItem {
            key: "art_2".into(),
            title: "Solar Drift".into(),
            subtitle: "112 plays".into(),
            thumb: Some("verify://cover_2".into()),
            plays: 112,
            seconds: 26_100,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "UC_solar".into(),
                params: None,
                kind: Some(ItemKind::Artist),
            }),
            artists: Vec::new(),
            album: None,
        },
        RankedItem {
            key: "art_3".into(),
            title: "Kestrel Wave".into(),
            subtitle: "96 plays".into(),
            thumb: Some("verify://cover_3".into()),
            plays: 96,
            seconds: 22_800,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "UC_kestrel".into(),
                params: None,
                kind: Some(ItemKind::Artist),
            }),
            artists: Vec::new(),
            album: None,
        },
        RankedItem {
            key: "art_4".into(),
            title: "Deep Current".into(),
            subtitle: "81 plays".into(),
            thumb: Some("verify://cover_5".into()),
            plays: 81,
            seconds: 19_400,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "UC_deep".into(),
                params: None,
                kind: Some(ItemKind::Artist),
            }),
            artists: Vec::new(),
            album: None,
        },
    ];

    let top_albums = vec![
        RankedItem {
            key: "alb_1".into(),
            title: "Neon Reflections".into(),
            subtitle: "Aurora Signal".into(),
            thumb: Some("verify://cover_1".into()),
            plays: 94,
            seconds: 22_372,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "MPREb_1".into(),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            artists: vec![Link {
                text: "Aurora Signal".into(),
                browse: None,
            }],
            album: None,
        },
        RankedItem {
            key: "alb_2".into(),
            title: "Golden Hours".into(),
            subtitle: "Solar Drift".into(),
            thumb: Some("verify://cover_2".into()),
            plays: 72,
            seconds: 15_408,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "MPREb_2".into(),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            artists: vec![Link {
                text: "Solar Drift".into(),
                browse: None,
            }],
            album: None,
        },
        RankedItem {
            key: "alb_3".into(),
            title: "Tidal Circuits".into(),
            subtitle: "Kestrel Wave".into(),
            thumb: Some("verify://cover_3".into()),
            plays: 65,
            seconds: 16_380,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "MPREb_3".into(),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            artists: vec![Link {
                text: "Kestrel Wave".into(),
                browse: None,
            }],
            album: None,
        },
        RankedItem {
            key: "alb_4".into(),
            title: "Pacific Nocturne".into(),
            subtitle: "Deep Current".into(),
            thumb: Some("verify://cover_5".into()),
            plays: 53,
            seconds: 14_204,
            video_id: None,
            browse: Some(BrowseTarget {
                id: "MPREb_5".into(),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            artists: vec![Link {
                text: "Deep Current".into(),
                browse: None,
            }],
            album: None,
        },
    ];

    let hourly_weights: [u64; 24] = [
        1_200, 600, 300, 0, 0, 400, 1_800, 4_200, 7_600, 9_400, 11_200, 10_800, 12_400, 11_600,
        13_100, 14_800, 16_200, 15_400, 13_900, 11_200, 9_800, 6_500, 2_800, 1_000,
    ];
    let hour_bars: Vec<BarPoint> = hourly_weights
        .into_iter()
        .enumerate()
        .map(|(h, seconds)| BarPoint {
            key: format!("{h:02}"),
            label: if h % 6 == 0 {
                format!("{h:02}:00")
            } else {
                String::new()
            },
            tooltip: format!("{h:02}:00 to {:02}:00", (h + 1) % 24),
            seconds,
        })
        .collect();

    ListeningSummary {
        total_seconds,
        total_plays: 742,
        unique_tracks: 218,
        unique_artists: 64,
        has_any_plays: true,
        has_podcasts: true,
        bars,
        hour_bars,
        top_tracks,
        top_artists,
        top_albums,
    }
}

fn build_verify_downloads_snapshot() -> ytmusic_core::DownloadSnapshot {
    let mut tracks = HashMap::new();
    let dl_entries = [
        (
            "ver_t1",
            "Midnight Horizon",
            "Aurora Signal",
            "Neon Reflections",
            238,
            "3:58",
            "verify://cover_1",
            7_600_000_u64,
            "col_neon",
        ),
        (
            "ver_t2",
            "Velvet Echoes",
            "Solar Drift",
            "Golden Hours",
            214,
            "3:34",
            "verify://cover_2",
            6_840_000_u64,
            "col_golden",
        ),
        (
            "ver_t3",
            "Glass Architecture",
            "Kestrel Wave",
            "Neon Reflections",
            252,
            "4:12",
            "verify://cover_3",
            8_120_000_u64,
            "col_neon",
        ),
        (
            "ver_t4",
            "Crimson Polaroid",
            "Lumen Park",
            "Golden Hours",
            197,
            "3:17",
            "verify://cover_4",
            6_210_000_u64,
            "col_golden",
        ),
    ];

    for (idx, (vid, title, artist, album, secs, dur_txt, cover, size, col)) in
        dl_entries.into_iter().enumerate()
    {
        tracks.insert(
            vid.to_owned(),
            DownloadedTrack {
                video_id: vid.to_owned(),
                title: title.to_owned(),
                artists: vec![Link {
                    text: artist.to_owned(),
                    browse: None,
                }],
                album: Some(Link {
                    text: album.to_owned(),
                    browse: None,
                }),
                duration_seconds: secs,
                duration_text: dur_txt.to_owned(),
                file: format!("{title} [{vid}].opus"),
                cover: Some(cover.to_owned()),
                size_bytes: size,
                format: "opus".to_owned(),
                bitrate_kbps: Some(256),
                added_at_ms: 1_760_000_000_000 + (idx as i64) * 1000,
                collection_ids: vec![col.to_owned()],
            },
        );
    }

    let mut collections = HashMap::new();
    collections.insert(
        "col_neon".to_owned(),
        DownloadedCollection {
            id: "col_neon".to_owned(),
            playlist_id: Some("PL_neon".to_owned()),
            kind: ItemKind::Album,
            title: "Neon Reflections".to_owned(),
            subtitle: "Aurora Signal · 2026".to_owned(),
            cover: Some("verify://cover_1".to_owned()),
            track_ids: vec!["ver_t1".to_owned(), "ver_t3".to_owned()],
            added_at_ms: 1_760_000_000_000,
            updated_at_ms: 1_760_000_005_000,
        },
    );
    collections.insert(
        "col_golden".to_owned(),
        DownloadedCollection {
            id: "col_golden".to_owned(),
            playlist_id: Some("PL_golden".to_owned()),
            kind: ItemKind::Album,
            title: "Golden Hours".to_owned(),
            subtitle: "Solar Drift · 2025".to_owned(),
            cover: Some("verify://cover_2".to_owned()),
            track_ids: vec!["ver_t2".to_owned(), "ver_t4".to_owned()],
            added_at_ms: 1_760_000_001_000,
            updated_at_ms: 1_760_000_004_000,
        },
    );

    let jobs = vec![DownloadJob {
        video_id: "ver_t5".to_owned(),
        title: "Coastline Telemetry".to_owned(),
        artist: "Deep Current".to_owned(),
        thumb_url: Some("verify://cover_5".to_owned()),
        collection_id: None,
        status: DownloadJobStatus::Downloading,
        progress: 68,
        speed: Some("4.2 MB/s".to_owned()),
        error: None,
    }];

    ytmusic_core::DownloadSnapshot {
        tracks,
        collections,
        jobs,
        paused: false,
        directory: "~/Music/YTMusic".to_owned(),
        total_bytes: 28_770_000,
        engine_status: EngineStatus::Ready,
        engine_version: Some("2026.12.01".to_owned()),
    }
}

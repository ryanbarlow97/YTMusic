use crate::instance::{Call, Command};
use crate::message::{AppMessage, PlaylistAddition};
use crate::services::{self, Services};
use crate::subscriptions;
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{self, image as iced_image};
use iced::{
    Element, Point, Size, Subscription, Task, Theme, Vector, clipboard, system, theme, window,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use ytmusic_audio::{
    AudioCommand, AudioEvent, AudioSource, LoopBounds, NextSong, SpectrumFrame, VideoSource,
    VideoTrouble,
};
use ytmusic_auth::AuthCookies;
use ytmusic_core::{
    AbLoop, AccountInfo, AppPaths, AppearanceScheme, BarPoint, BrowseTarget, Chip,
    DownloadCollectionRequest, DownloadJob, DownloadJobStatus, DownloadTrackRequest,
    DownloadedCollection, DownloadedTrack, Endpoint, EngineStatus, EqPreset, Identity, Item,
    ItemKind, LEVEL_BANDS, LikeStatus, Link, ListeningSummary, LyricLine, Lyrics, Mark, Page,
    PanelTab, ParsedQueue, PinnedItem, Place, PlayRecord, PlaybackState, PrevAction, QueueItem,
    QueueManager, RankedItem, RepeatMode, ResolvedStream, Route, Section, SectionLayout, Segment,
    SettingsTab, Settler, SidebarLibraryTab, Skip, Skips, SleepMode, SleepTick, SleepTimer,
    StatsRange, Thumbnail, Track, VideoQuality, VideoType, WatchEndpoint, best_thumbnail,
    builtin_eq_presets, clock, is_podcast_track, line_up_video_offset, load_config,
    normalize_playlist_id, nudge_offset_wide, parse_duration_str, parse_ytm_url, save_config,
};
use ytmusic_integrations::awake::{Awake, Keep};
use ytmusic_integrations::taskbar::Taskbar;
use ytmusic_integrations::{AuthorizedApp, IntegrationEvent, IntegrationManager, PairingDecision};
use ytmusic_ui::commands::matching_commands;
use ytmusic_ui::menus::{MenuAbout, MenuState, PLAYLIST_FIELD_ID};
use ytmusic_ui::overlays::sound_panel::SOUND_PRESET_NAME_INPUT_ID;
use ytmusic_ui::shell::suggestions::{Suggested, suggested};
use ytmusic_ui::shell::top_bar::SEARCH_INPUT_ID;
use ytmusic_ui::shell::{side_panel, sidebar};
use ytmusic_ui::stylesheet::Stylesheet;
use ytmusic_ui::views::collection::COLLECTION_FILTER_INPUT_ID;
use ytmusic_ui::views::downloads::{format_bytes, kept_songs, listed_songs};
use ytmusic_ui::widgets::controls::format_keybind;
use ytmusic_ui::widgets::crossing::{Crossing, Step};
use ytmusic_ui::widgets::drag::{Drag, DropTarget, song_id};
use ytmusic_ui::widgets::key_list::{To, step, to_list};
use ytmusic_ui::widgets::overlays::{
    COMMAND_PALETTE_INPUT_ID, MODAL_PLAYLIST_FILTER_INPUT_ID, MODAL_PLAYLIST_TITLE_INPUT_ID,
    ModalKind, Privacy, RevealSelectedCommand, next_command_id,
};
use ytmusic_ui::widgets::picture_loader::picture_loader;
use ytmusic_ui::widgets::slide::Slide;
use ytmusic_ui::widgets::toasts::Toast;
use ytmusic_ui::widgets::track_table::{SortDir, TrackSort};
use ytmusic_ui::{
    HotkeySlot, MAIN_SCROLLABLE_ID, Palette, Seed, UiMessage, UiState, color_to_f32,
    main_window_view, miniplayer, miniplayer_view, seed_of,
};

const BETWEEN_LETTERS: Duration = Duration::from_millis(130);
const MAX_HISTORY_LEN: usize = 64;
const GLOW_CROSSFADE_SECS: f32 = 1.4;
/// From here on, what stands in for a page that is loading does not change any more.
const SKELETON_SETTLED: f32 = 0.5;
/// The seek bar is not longer than this many pixels, as a rule.
const SEEK_BAR_STEPS: f64 = 800.0;
const STAGE_IDLE_TIMEOUT: Duration = Duration::from_millis(3200);
const BARS_FADE_SECS: f32 = 0.5;
/// 33⅓ turns a minute, in radians a second.
const RECORD_TURN: f32 = 3.49;
const TOAST_LIFETIME: Duration = Duration::from_secs(4);
const MOST_TOASTS: usize = 3;
/// What a song is called until YouTube has told its name.
pub(crate) const UNNAMED: &str = "Loading track…";
const PLAY_RECORD_THRESHOLD_SECS: f64 = 20.0;
const PLAY_RECORD_STEP_SECS: f64 = 10.0;
/// A crash loses no more of the place in a song than this.
const PLACE_STEP_SECS: f64 = 10.0;
const INTEGRATION_PROGRESS_THROTTLE: Duration = Duration::from_secs(1);

/// YouTube takes a moment until it lists what has just changed.
const LISTED_AFTER: Duration = Duration::from_millis(1200);
const ACCEPTS_FOR: Duration = Duration::from_mins(5);
/// How often a start without a window looks for a tray, which may come after the app when someone logs in.
const TRAY_LOOKS: u32 = 6;
const BETWEEN_TRAY_LOOKS: Duration = Duration::from_secs(2);
/// On X11 the key that runs a command takes the keyboard from the window while it is held.
const KEY_TAKES: Duration = Duration::from_millis(500);
/// The longest that the old window stays once the new one has drawn its first picture.
const HANDS_OVER: Duration = Duration::from_millis(500);

mod account;
mod card;
mod cast;
mod menus;
mod pages;
mod queue;
mod selection;
mod upkeep;

pub use account::SiteNews;
use account::SiteWindow;
use cast::Cast;
use pages::is_home_id;
use pages::{Pages, Tint, Visit};
use queue::{Growth, NextUp, Upcoming};

/// Command-line launch options parsed in `main.rs` and passed into [`YtMusicApp::boot`].
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub force_offline: bool,
    pub verify_screenshots: Option<PathBuf>,
    pub initial_url: Option<String>,
    pub command: Option<Command>,
}

#[derive(Debug, Clone)]
enum PendingConfirm {
    DeletePlaylist {
        playlist_id: String,
        title: String,
    },
    ClearDownloads,
    RemoveDownloadedCollection {
        collection_id: String,
        title: String,
    },
}

#[derive(Debug, Clone)]
enum ToastActionKind {
    Navigate(Route),
    OpenSignIn,
    Restart,
    AddAgain(PlaylistAddition),
    ShiftLyricsBack {
        video_id: String,
        offset_secs: f64,
        was_unsure: bool,
    },
}

/// Native multi-window Iced 0.14 application state machine for YTMusic.
pub struct YtMusicApp {
    services: Services,
    ui: UiState,
    queue: QueueManager,
    settler: Settler,
    ab_loop: AbLoop,
    sleep: SleepTimer,
    history_back: Vec<Visit>,
    history_fwd: Vec<Visit>,
    last_visit: u64,
    page_gen: u64,
    playback_gen: u64,
    last_number: u64,
    counterpart_segments: HashMap<String, (String, Vec<Segment>)>,
    last_play_tick: Option<Instant>,
    accumulated_play_secs: f64,
    /// The row of this play in the history, and how many seconds it has there.
    kept_play: Option<(i64, f64)>,
    /// Where this song was when that was last written down, and how long it was then.
    kept_place: Option<(f64, f64)>,
    pending_lastfm_token: Option<String>,
    pending_confirm: Option<PendingConfirm>,
    signin_cancel: Option<Arc<AtomicBool>>,
    site_window: Option<SiteWindow>,
    stage_last_activity: Instant,
    next_toast_id: u64,
    last_anim_instant: Option<Instant>,
    pages: Pages,
    /// What gives the page its light and colours, or those that may, until all of them are known.
    page_lights: Vec<String>,
    is_page_lit: bool,
    /// The sleeve that the pointer was on last, if the page takes its light from that.
    spotlight: Option<String>,
    track_light: Option<String>,
    lights_on_their_way: HashSet<String>,
    shell_tint: Tint,
    page_tint: Tint,

    // Multi-window lifecycle
    main_window: Option<window::Id>,
    /// Where it is, if it knows. On Wayland no window does.
    main_at: Option<Point>,
    mini_window: Option<window::Id>,
    /// There was no window that the miniplayer stands in for.
    mini_from_tray: bool,
    /// What had the keyboard last, and when it lost it.
    in_front: Option<(window::Id, Option<Instant>)>,
    /// How often to look for a tray before the window opens after all.
    tray_looks: u32,
    /// Whether the open window is where the user wants it. One that had to be moved to be within reach is
    /// not, until someone drags it.
    keeps_place: bool,
    /// Those that close once the one that takes their place is on screen.
    leaving: Vec<window::Id>,
    /// The last one that took the place of another and was drawn.
    drawn: Option<window::Id>,
    closing_app: bool,

    // Playback, lyrics, related & integration coordination
    pending_stream_autoplay: bool,
    /// Lists being downloaded whose other songs are still being looked up.
    growing_downloads: HashSet<String>,
    pending_stream_start_secs: f64,
    /// What is not music in the song, and is left out.
    skips: Skips,
    /// The song was over before the player was through with it, and what that still reports is late.
    ended_early: bool,
    pending_playlist_start: Option<String>,
    /// The field that someone wants to type in once the full screen player is gone.
    field_behind_stage: Option<&'static str>,
    current_lyrics_browse_id: Option<String>,
    current_related_browse_id: Option<String>,
    /// The song that the page of related music belongs to.
    related_of: Option<String>,
    /// What the addresses of its video have to be asked with.
    video_headers: Vec<(String, String)>,
    next_up: Option<NextUp>,
    /// It is known where the song is played from.
    sound_found: bool,
    /// The song has been opened there, and is where it is to start.
    sound_opened: bool,
    /// That is being looked up.
    looking_up: bool,
    /// How often the sound of this song had to be looked up again, and how many songs in a row could not be
    /// played.
    sound_repairs: u32,
    unplayable: u32,
    growth: Growth,
    /// The video of this song was asked for by itself, which happens once.
    video_asked_for: Option<String>,
    /// How often its address had to be asked for again, and when it last broke.
    video_repairs: u32,
    video_broke: Option<Instant>,
    /// This many lines or more turned out to be too much for the video of this song.
    video_ceiling: Option<u32>,
    /// Counts the clicks on the video, to tell one from two, and when one of them stopped or started it.
    video_presses: u64,
    video_pressed: Option<Instant>,
    last_integration_push: Option<Instant>,
    /// Goes up whenever new companions are accepted or not any more.
    accepting_since: u64,
    config_dirty: bool,
    toast_actions: HashMap<u64, ToastActionKind>,
    toast_deadlines: HashMap<u64, Instant>,
    awake: Awake,
    taskbar: Taskbar,
    left_popovers: Option<Instant>,
    cast: Cast,
    looks_for_youtube: bool,
    /// Dropping it stops the download.
    update_on_its_way: Option<iced::task::Handle>,
    told_of_update: Option<String>,
    /// Songs whose lyrics were looked up before they are played.
    lyrics_ahead: HashSet<String>,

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
                config.window.width.clamp(560.0, 3840.0),
                config.window.height.clamp(420.0, 2160.0),
                config.window.maximized,
            )
        };

        let mut ui = UiState {
            config: config.clone(),
            viewport_w: main_w,
            viewport_h: main_h,
            is_wayland: std::env::var_os("WAYLAND_DISPLAY").is_some(),
            pins,
            downloads: downloads_snap,
            ..UiState::default()
        };
        ui.player.volume = initial_vol;
        ui.search.history = search_history;
        ui.lately = services.storage.lately().unwrap_or_default();
        ui.sound.presets = eq_presets;
        ui.account.signed_in = services.client.is_signed_in();
        ui.has_site_window = ytmusic_auth::find_chromium_app_binary().is_some();
        ui.is_without_card = config.appearance.without_card;
        if let Some(file) = &config.appearance.stylesheet
            && config.appearance.use_stylesheet
            && let Ok(css) = std::fs::read_to_string(file)
        {
            ytmusic_ui::theme::use_stylesheet(Some(Stylesheet::parse(&css)));
        }
        ui.integrations.autostart_enabled = autostart_enabled;
        ui.integrations.lastfm_connected = lastfm_connected;
        ui.sidebar_library.tab = config.appearance.library_tab;
        ui.listening.include_podcasts = config.appearance.podcasts_counted;
        ui.palette = Palette::from_scheme(
            Seed::DEFAULT,
            config.appearance.scheme,
            true,
            config.appearance.colour_from_artwork,
        );
        ui.shell_palette = ui.palette;

        ui.window_maximized = maximized;
        let command = opts.command.filter(|_| opts.verify_screenshots.is_none());
        // macOS has no tray here
        let is_hidden = !cfg!(target_os = "macos") && command == Some(Command::StartHidden);
        let has_window = !is_hidden && command != Some(Command::Miniplayer);
        let (main_window, open_main_task) = has_window
            .then(|| window::open(main_window_settings(Size::new(main_w, main_h), maximized)))
            .unzip();

        let taskbar = Taskbar::new(services.integrations.events());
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
            last_visit: 0,
            page_gen: 0,
            playback_gen: 0,
            last_number: 0,
            counterpart_segments: HashMap::new(),
            last_play_tick: None,
            accumulated_play_secs: 0.0,
            kept_play: None,
            kept_place: None,
            pending_lastfm_token: None,
            pending_confirm: None,
            signin_cancel: None,
            site_window: None,
            stage_last_activity: now,
            next_toast_id: 1,
            last_anim_instant: None,
            pages: Pages::default(),
            page_lights: Vec::new(),
            is_page_lit: false,
            spotlight: None,
            track_light: None,
            lights_on_their_way: HashSet::new(),
            shell_tint: Tint::default(),
            page_tint: Tint::default(),
            main_window,
            main_at: None,
            mini_window: None,
            mini_from_tray: false,
            in_front: None,
            tray_looks: 0,
            keeps_place: false,
            leaving: Vec::new(),
            drawn: None,
            closing_app: false,
            pending_stream_autoplay: true,
            growing_downloads: HashSet::new(),
            pending_stream_start_secs: 0.0,
            skips: Skips::default(),
            ended_early: false,
            pending_playlist_start: None,
            field_behind_stage: None,
            current_lyrics_browse_id: None,
            current_related_browse_id: None,
            related_of: None,
            video_headers: Vec::new(),
            next_up: None,
            sound_found: false,
            sound_opened: false,
            looking_up: false,
            sound_repairs: 0,
            unplayable: 0,
            growth: Growth::default(),
            video_asked_for: None,
            video_repairs: 0,
            video_broke: None,
            video_ceiling: None,
            video_presses: 0,
            video_pressed: None,
            last_integration_push: None,
            accepting_since: 0,
            config_dirty: false,
            toast_actions: HashMap::new(),
            toast_deadlines: HashMap::new(),
            awake: Awake::new(),
            taskbar,
            left_popovers: None,
            cast: Cast::default(),
            looks_for_youtube: false,
            update_on_its_way: None,
            told_of_update: None,
            lyrics_ahead: HashSet::new(),
            verify_dir: opts.verify_screenshots.clone(),
            verify_started: false,
        };

        app.sync_integration_health_from_lock();
        app.populate_local_download_covers();

        let mut tasks = vec![system::theme().map(AppMessage::SystemThemeDetected)];
        tasks.extend(open_main_task.map(|opened| opened.map(AppMessage::WindowOpened)));
        if command == Some(Command::Miniplayer) {
            tasks.push(app.toggle_miniplayer());
        }
        if is_hidden {
            app.tray_looks = TRAY_LOOKS;
        }

        if let Some(ref verify_dir) = opts.verify_screenshots {
            let _ = std::fs::create_dir_all(verify_dir);
            app.setup_verify_mode_fixtures();
            return (app, batch_tasks(tasks));
        }

        // A throwaway session leaves the links of the desktop alone
        if std::env::var_os("YTMUSIC_DATA_DIR").is_none() {
            std::thread::spawn(ytmusic_integrations::links::claim);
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
        tasks.push(app.of_account(Task::perform(
            services::fetch_account(client_for_acct),
            AppMessage::AccountLoaded,
        )));

        // Optional read-only GitHub Releases update check
        if app.ui.config.integrations.check_for_updates {
            tasks.push(app.look_for_updates());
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
                    let place = app.services.storage.last_place().unwrap_or_default();
                    let place = place.filter(|place| place.video_id == last_vid);
                    let ep = WatchEndpoint {
                        video_id: Some(last_vid),
                        playlist_id: app.ui.config.window.last_playlist_id.clone(),
                        params: None,
                        index: None,
                    };
                    let autoplay = !app.ui.config.playback.continue_paused;
                    tasks.push(app.play_watch_endpoint(ep, autoplay));
                    if let Some(place) = place {
                        tasks.push(app.go_on_at(place.start_secs(), place.duration_secs));
                    }
                }
            }
        }

        (app, batch_tasks(tasks))
    }

    pub fn title(&self, window_id: window::Id) -> String {
        if Some(window_id) == self.mini_window {
            return "YTMusic Miniplayer".to_string();
        }
        let track = self.ui.player.track.as_ref();
        if let Some(track) = track.filter(|track| !track.title.trim().is_empty()) {
            let artist = track_display_artist(track);
            if artist.is_empty() {
                return track.title.clone();
            }
            return format!("{} by {artist}", track.title);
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
        self.ui.shell_palette.iced_theme()
    }

    /// Everything in the main window is as large as the settings say.
    pub fn scale_factor(&self, window_id: window::Id) -> f32 {
        if Some(window_id) == self.mini_window {
            return 1.0;
        }
        f32::from(self.ui.config.appearance.zoom.clamp(50, 200)) / 100.0
    }

    /// How far the song is, for the taskbar.
    fn shown_progress(&self) -> Option<f64> {
        let player = &self.ui.player;
        let is_wanted = self.ui.config.playback.progress_in_taskbar && self.verify_dir.is_none();
        let track = player.track.as_ref().filter(|_| is_wanted)?;
        let is_known = !track.is_live && player.duration_secs > 0.0;
        is_known.then_some(player.position_secs / player.duration_secs)
    }

    pub fn subscription(&self) -> Subscription<AppMessage> {
        let need_periodic_tick = self.sleep.is_active()
            || !self.ui.toasts.is_empty()
            || self.config_dirty
            || (self.ui.is_playing() && self.verify_dir.is_none());
        subscriptions::build_subscriptions(
            self.is_animating(),
            need_periodic_tick,
            self.ui.config.integrations.check_for_updates && self.verify_dir.is_none(),
            self.window_here().filter(|_| !self.leaving.is_empty()),
            self.stylesheet(),
        )
    }

    /// The one that the app shows itself in.
    fn window_here(&self) -> Option<window::Id> {
        if self.ui.miniplayer_open {
            self.mini_window
        } else {
            self.main_window
        }
    }

    fn is_animating(&self) -> bool {
        if !self.leaving.is_empty() {
            // Until the new window is there, as these draw the old one as well
            return false;
        }
        let is_mini_moving = self.ui.miniplayer_open
            && self.ui.miniplayer_shown != f32::from(u8::from(self.ui.miniplayer_hovered));
        if self.main_window.is_none() {
            return is_mini_moving;
        }
        is_mini_moving
            || self.ui.stage.open
            || self.ui.stage.glow_blend < 1.0
            || self.ui.room_ambient_blend < 1.0
            || self.shell_tint.is_sliding()
            || self.page_tint.is_sliding()
            || (self.ui.page_loading && self.ui.page_waited < SKELETON_SETTLED)
    }

    pub fn view(&self, window_id: window::Id) -> Element<'_, AppMessage> {
        let view = if Some(window_id) == self.mini_window {
            miniplayer_view(&self.ui)
        } else {
            main_window_view(&self.ui)
        };
        let pointer = (Some(window_id) == self.main_window).then_some(&self.ui.pointer);
        let loader = picture_loader(&self.ui.images, pointer, UiMessage::LoadPictures);
        Element::from(widget::stack![view, loader]).map(AppMessage::Ui)
    }

    pub fn update(&mut self, message: AppMessage) -> Task<AppMessage> {
        let task = self.handle(message);
        self.awake.keep(match self.ui.is_playing() {
            _ if self.verify_dir.is_some() => Keep::Nothing,
            true if self.is_video_seen() => Keep::Screen,
            true => Keep::Computer,
            false => Keep::Nothing,
        });
        let has_song = self.ui.player.track.is_some();
        self.taskbar
            .show(self.shown_progress(), self.ui.is_playing(), has_song);
        task
    }

    fn handle(&mut self, message: AppMessage) -> Task<AppMessage> {
        match message {
            AppMessage::Ui(ui_msg) => self.handle_ui(ui_msg),

            AppMessage::WindowOpened(id) => self.handle_window_opened(id),

            AppMessage::WindowDrawn(id) => {
                if Some(id) != self.window_here() {
                    return Task::none();
                }
                if self.drawn.replace(id) == Some(id) {
                    return self.close_leaving();
                }
                // Its first picture may still be on its way to the screen. There is no second one before
                // it got there, and none at all while the old window hides it
                Task::perform(tokio::time::sleep(HANDS_OVER), move |()| {
                    AppMessage::WindowDrawn(id)
                })
            }

            #[cfg(windows)]
            AppMessage::NativeWindow(window) => {
                self.taskbar.belongs_to(window);
                let integrations = &self.services.integrations;
                integrations.belongs_to(window, &self.ui.config);
                Task::none()
            }

            AppMessage::WindowResized(id, size) => {
                // Windows leaves of minimised ones a strip that is lower than any window can be
                if cfg!(windows) && size.height + 1.0 < miniplayer::SMALLEST.height {
                    return Task::none();
                }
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
                    let was_seen = self.is_video_seen();
                    self.ui.miniplayer_size = (size.width, size.height);
                    // One that is no longer seen stops by itself after a moment, and goes on if it is
                    // back before that
                    if !was_seen && self.is_video_seen() {
                        self.sync_audio_spectrum_and_video();
                    }
                    if self.verify_dir.is_none() {
                        self.ui.config.window.mini_width = size.width;
                        self.ui.config.window.mini_height = size.height;
                        self.config_dirty = true;
                    }
                }
                Task::none()
            }

            AppMessage::WindowPlaced(id, had_to_move) => {
                self.keeps_place = !had_to_move;
                let is_known = if Some(id) == self.mini_window {
                    self.ui.config.window.mini_at.is_some()
                } else {
                    self.main_at.is_some()
                };
                if had_to_move || is_known {
                    return Task::none();
                }
                whereabouts(id)
            }

            AppMessage::WindowMoved(id) if self.keeps_place => whereabouts(id),
            AppMessage::WindowMoved(_) => Task::none(),

            AppMessage::WindowAt(id, at) => {
                if Some(id) == self.main_window {
                    self.main_at = Some(at);
                } else if Some(id) == self.mini_window {
                    self.ui.config.window.mini_at = Some((at.x, at.y));
                    self.config_dirty = true;
                }
                Task::none()
            }

            AppMessage::WindowFocused(id, true) => {
                self.in_front = Some((id, None));
                Task::none()
            }

            AppMessage::WindowFocused(id, false) => {
                if let Some((_, lost)) = self.in_front.as_mut().filter(|(last, _)| *last == id) {
                    *lost = Some(Instant::now());
                }
                Task::none()
            }

            AppMessage::WindowMaximizedChecked(is_max) => {
                self.ui.window_maximized = is_max;
                if self.verify_dir.is_none() && self.ui.config.window.maximized != is_max {
                    self.ui.config.window.maximized = is_max;
                    self.config_dirty = true;
                    // The place it goes back to may be on a screen that is gone
                    if !is_max
                        && self.keeps_place
                        && let Some(id) = self.main_window
                    {
                        self.keeps_place = false;
                        return bring_back(id);
                    }
                }
                Task::none()
            }

            AppMessage::WindowCloseRequested(id) => self.handle_window_close_requested(id),

            AppMessage::WindowClosed(id) => {
                if Some(id) == self.mini_window {
                    let was_open = self.ui.miniplayer_open;
                    self.mini_window = None;
                    if was_open && !self.closing_app {
                        return self.show_main_window();
                    }
                } else if Some(id) == self.main_window {
                    self.main_window = None;
                    if self.closing_app {
                        return leave();
                    }
                }
                Task::none()
            }

            AppMessage::SystemThemeDetected(mode) => {
                let dark = !matches!(mode, theme::Mode::Light);
                self.ui.system_dark = dark;
                self.services.integrations.system_is_dark(dark);
                if self.verify_dir.is_none() {
                    self.rebuild_palette();
                }
                Task::none()
            }

            AppMessage::KeyPressed(key, modifiers) => self.handle_key_pressed(key, modifiers),

            AppMessage::ModifiersHeld(held) => {
                self.ui.selection.held = held;
                Task::none()
            }

            AppMessage::AnimationTick(now) => self.handle_animation_tick(now),

            AppMessage::PeriodicTick(now) => self.handle_periodic_tick(now),

            // What it says while another device plays is about a song that it has let go of
            AppMessage::Audio(_) if self.ui.is_away() => Task::none(),
            AppMessage::Audio(ev) => self.handle_audio_event(ev),
            AppMessage::Cast(number, event) => self.device_says(number, event),
            AppMessage::DeviceFound(device) => {
                self.device_found(device);
                Task::none()
            }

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

            AppMessage::MoreLoaded {
                generation,
                section,
                result,
            } => self.handle_more_loaded(generation, section, result),

            AppMessage::WholeListLoaded {
                target,
                page,
                error,
            } => self.download_whole_list(&target, &page, error),

            AppMessage::RelatedLoaded { video_id, result } => {
                if self
                    .ui
                    .player
                    .track
                    .as_ref()
                    .is_some_and(|t| t.id == video_id)
                {
                    self.ui.related_loading = false;
                    self.ui.related_page = result.ok();
                    self.related_of = Some(video_id);
                }
                Task::none()
            }

            AppMessage::Connection(is_there) => self.connection_seen(is_there),

            AppMessage::SuggestFor(query) => {
                if self.ui.search.input.trim() != query || !self.ui.search.focused {
                    return Task::none();
                }
                let client = self.services.client.clone();
                Task::perform(
                    services::fetch_suggestions_list(client, query.clone()),
                    move |result| AppMessage::SuggestionsLoaded { query, result },
                )
            }

            AppMessage::SuggestionsLoaded { query, result } => {
                let is_wanted = self.ui.search.input.trim() == query.trim();
                let Some(suggestions) = result.ok().filter(|_| is_wanted) else {
                    return Task::none();
                };
                let mut tasks = Vec::new();
                let items = suggestions.iter().filter_map(|found| found.item.as_ref());
                for url in items.filter_map(|item| best_thumbnail(&item.thumbs, 72)) {
                    self.enqueue_image_fetch(url.to_owned(), &mut tasks);
                }
                self.ui.search.suggestions = suggestions;
                batch_tasks(tasks)
            }

            AppMessage::OfAccount(session, message) => {
                if session == self.services.client.session() {
                    self.handle(*message)
                } else {
                    Task::none()
                }
            }

            AppMessage::Site(closes, _) if closes.load(Ordering::Relaxed) => Task::none(),
            AppMessage::Site(_, news) => self.site_said(news),

            AppMessage::AccountsLoaded(accounts) => {
                self.ui.accounts = accounts;
                Task::none()
            }

            AppMessage::AccountLoaded(account) if self.has_lost_account(&account) => {
                self.identify_as(Identity::default());
                self.show_account()
            }

            AppMessage::AccountLoaded(account) => {
                let mut tasks = Vec::new();
                if let Some(url) = account.avatar.as_deref() {
                    self.enqueue_image_fetch(url.to_owned(), &mut tasks);
                }
                let signed_in = account.signed_in;
                self.ui.account = account;
                if signed_in {
                    let client = self.services.client.clone();
                    let accounts = services::fetch_accounts(client);
                    let accounts = Task::perform(accounts, AppMessage::AccountsLoaded);
                    tasks.push(self.of_account(accounts));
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

            AppMessage::ListToDownload {
                target,
                title,
                result,
            } => match result {
                Ok(page) => self.download_page(target, page),
                Err(reason) => {
                    self.push_error_toast(format!("Could not download {title}. {reason}"));
                    Task::none()
                }
            },

            AppMessage::AcceptedLongEnough(since) if since == self.accepting_since => {
                self.accept_companions(false)
            }

            AppMessage::AcceptedLongEnough(_) => Task::none(),

            AppMessage::QueuedByCompanion { index, items } => {
                let was_empty = self.queue.is_empty();
                for (place, mut item) in (index..).zip(items) {
                    self.enrich_track_local(&mut item.track);
                    item.is_automix = false;
                    self.queue.insert(item, place);
                }
                if was_empty && !self.queue.is_empty() {
                    return self.handle_ui(UiMessage::PlayQueueIndex(0));
                }
                self.sync_queue_to_ui();
                self.push_integration_snapshot()
            }

            AppMessage::ListForQueue { title, next, items } => {
                self.put_list_in_queue(&title, next, items)
            }

            AppMessage::SongInLibrary {
                item,
                saved,
                result,
            } => {
                match result {
                    Ok(()) => {
                        let tab = ytmusic_core::LibraryTab::Songs;
                        self.pages.forget(&Route::Library { tab });
                        self.push_info_toast(if saved {
                            "Saved to library"
                        } else {
                            "Removed from library"
                        });
                    }
                    Err(reason) => {
                        self.mark_in_library(&item, !saved);
                        self.push_error_toast(format!("Could not update the library. {reason}"));
                    }
                }
                Task::none()
            }

            AppMessage::QueueGrew {
                queue,
                items,
                token,
            } => self.queue_grew(queue, items, token),

            AppMessage::YouTubeAnswered {
                generation,
                is_there,
            } => self.youtube_answered(generation, is_there),

            AppMessage::NextFound { generation, result } => {
                self.next_found(generation, result);
                Task::none()
            }

            AppMessage::StreamResolved {
                generation,
                video_id,
                result,
            } => self.handle_stream_resolved(generation, video_id, result),

            AppMessage::MarksFound { generation, marks } => match marks {
                // It may have been turned off again
                Ok(marks)
                    if generation == self.playback_gen
                        && self.ui.config.playback.skip_non_music =>
                {
                    self.take_marks(marks);
                    self.push_integration_snapshot()
                }
                Ok(_) => Task::none(),
                Err(error) => {
                    tracing::info!("What is not music could not be found out: {error}");
                    Task::none()
                }
            },

            AppMessage::LyricsLoaded {
                video_id,
                lyrics,
                offset_secs,
            } => {
                if self.ui.lyrics.video_id.as_deref() == Some(video_id.as_str()) {
                    self.ui.lyrics.loading = false;
                    self.ui.lyrics.offset_secs = offset_secs;
                    self.ui.lyrics.lyrics = lyrics;
                    self.ui.lyrics.before.clear();
                    self.ui.stage.has_words = self.ui.lyrics.lyrics.as_ref().is_some_and(|words| {
                        !words.lines.is_empty()
                            || words
                                .plain
                                .as_deref()
                                .is_some_and(|plain| !plain.trim().is_empty())
                    });
                    self.light_lyric_at(self.ui.effective_position());
                    return self.find_lyrics_ahead();
                }
                Task::none()
            }

            AppMessage::ImageFetched { url, bytes } => self.handle_image_fetched(url, bytes),

            AppMessage::VideoFound { generation, result } => {
                self.handle_video_found(generation, result);
                Task::none()
            }

            AppMessage::VideoPressed(press) => {
                if press == self.video_presses {
                    self.video_pressed = Some(Instant::now());
                    return self.toggle_play_pause();
                }
                Task::none()
            }

            AppMessage::PictureReady { url, ready } => {
                self.handle_picture_ready(url, ready);
                Task::none()
            }

            AppMessage::LightReady { url, light } => {
                self.handle_light_ready(url, light);
                Task::none()
            }

            AppMessage::PlaylistOptionsLoaded { video_id, result } => {
                let in_menu = self
                    .ui
                    .menu
                    .as_mut()
                    .filter(|open| open.about.songs().first() == Some(&video_id));
                if let Some(playlists) = in_menu.and_then(|open| open.playlists.as_mut()) {
                    playlists.options = Some(result);
                    return operation::focus(widget::Id::new(PLAYLIST_FIELD_ID));
                }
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
                    self.enqueue_image_fetch(url, &mut tasks);
                }
                batch_tasks(tasks)
            }

            AppMessage::AddedToPlaylist { addition, added } => {
                let title = addition.title.clone();
                match added {
                    Ok(true) => {
                        self.pages.playlist_changed(&addition.playlist_id);
                        self.push_info_toast(format!("Added to {title}"));
                        return playlists_change_soon(Some(addition.playlist_id));
                    }
                    Ok(false) => self.push_action_toast(
                        format!("Already in {title}"),
                        "Add anyway",
                        ToastActionKind::AddAgain(addition),
                    ),
                    Err(reason) => {
                        self.push_error_toast(format!("Could not add to {title}. {reason}"));
                    }
                }
                Task::none()
            }

            AppMessage::CollectionSaved {
                playlist_id,
                saved,
                is_album,
                result,
            } => {
                if let Err(reason) = result {
                    let page = self.ui.current_page.as_mut();
                    if let Some(header) = page.and_then(|page| page.header.as_mut())
                        && header.playlist_id.as_ref() == Some(&playlist_id)
                    {
                        header.saved = Some(!saved);
                    }
                    self.push_error_toast(format!("Could not update the library. {reason}"));
                    return Task::none();
                }
                let route = self.ui.route.clone();
                self.pages.forget(&route);
                self.push_info_toast(if saved {
                    "Saved to library"
                } else {
                    "Removed from library"
                });
                if is_album {
                    return Task::perform(tokio::time::sleep(LISTED_AFTER), |()| {
                        AppMessage::AlbumsChanged
                    });
                }
                playlists_change_soon(None)
            }

            AppMessage::AlbumsChanged => {
                let tab = ytmusic_core::LibraryTab::Albums;
                self.pages.forget(&Route::Library { tab });
                self.fetch_sidebar_library_tab(SidebarLibraryTab::Albums, true)
            }

            AppMessage::PlaylistEdited {
                playlist_id,
                result,
            } => {
                self.pages.playlist_changed(&playlist_id);
                let done = self.update(AppMessage::MutationFinished {
                    result,
                    refresh_page: false,
                });
                Task::batch([done, playlists_change_soon(Some(playlist_id))])
            }

            AppMessage::PlaylistDeleted {
                playlist_id,
                result,
            } => {
                if result.is_ok() {
                    let storage = &self.services.storage;
                    let bare = normalize_playlist_id(&playlist_id).to_owned();
                    for id in [&playlist_id, &format!("VL{bare}"), &bare] {
                        let _ = storage.remove_pin(id);
                    }
                    self.ui.pins = storage.list_pins().unwrap_or_default();
                    self.services.integrations.playlist_deleted(bare);
                }
                self.update(AppMessage::PlaylistEdited {
                    playlist_id,
                    result,
                })
            }

            AppMessage::StartedAgain(Call::Do(command)) => self.obey(command),

            AppMessage::LookForTray => self.apply_integrations_config(),

            AppMessage::StartedAgain(Call::Open(link)) => {
                let shown = self.show_main_window();
                let Some(endpoint) = link.as_deref().and_then(parse_ytm_url) else {
                    return shown;
                };
                let opened = match endpoint {
                    Endpoint::Browse(target) => self.handle_ui(UiMessage::OpenBrowse(target)),
                    Endpoint::Watch(ep) => self.play_watch_endpoint(ep, true),
                };
                Task::batch([shown, opened])
            }

            AppMessage::TabsLoaded { generation, parsed } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.current_related_browse_id = parsed.related_browse_id;
                self.ui.related_loading = false;
                if self.current_related_browse_id.is_none() {
                    self.related_of = self.ui.player.track.as_ref().map(|track| track.id.clone());
                    self.ui.related_page = None;
                }
                self.want_related()
            }

            AppMessage::PlaylistRenewed { route, result } => self.playlist_renewed(route, result),

            AppMessage::PlaylistsChanged(changed) => {
                let tab = ytmusic_core::LibraryTab::Playlists;
                self.pages.forget(&Route::Library { tab });
                let mut tasks =
                    vec![self.fetch_sidebar_library_tab(SidebarLibraryTab::Playlists, true)];
                if self.ui.route == (Route::Library { tab }) {
                    tasks.push(self.refresh_current_route(true));
                }
                if let Some(id) = changed {
                    tasks.push(self.renew_playlist(&id));
                }
                batch_tasks(tasks)
            }

            AppMessage::PlaylistCreated(result) => {
                match result {
                    Ok((id, title)) => {
                        if matches!(self.ui.modal, Some(ModalKind::CreatePlaylist { .. })) {
                            self.ui.modal = None;
                        }
                        let target = BrowseTarget {
                            id: format!("VL{id}"),
                            params: None,
                            kind: Some(ItemKind::Playlist),
                        };
                        let integrations = &self.services.integrations;
                        integrations.playlist_created(id, title.clone());
                        self.push_action_toast(
                            format!("Created {title}"),
                            "Open",
                            ToastActionKind::Navigate(Route::Browse { target }),
                        );
                        return playlists_change_soon(None);
                    }
                    Err(reason) => {
                        if let Some(ModalKind::CreatePlaylist { busy, error, .. }) =
                            self.ui.modal.as_mut()
                        {
                            *busy = false;
                            *error = Some(reason);
                        } else {
                            self.push_error_toast(reason);
                        }
                    }
                }
                Task::none()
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
                                let tab = SidebarLibraryTab::Playlists;
                                tasks.push(self.fetch_sidebar_library_tab(tab, true));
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
                    self.ui.listening.summary = summary;
                    self.ui.listening.loading = false;
                    let mut tasks = Vec::new();
                    if self.ui.route == Route::Listening {
                        let light = self.listening_light();
                        self.light_page(light, &mut tasks);
                    }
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
                    Ok((session_key, username)) => {
                        self.services
                            .integrations
                            .set_lastfm_session(Some(session_key));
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

            AppMessage::LookForUpdates => self.look_for_updates(),

            AppMessage::UpdateCheckFinished(result) => {
                self.ui.integrations.update_checking = false;
                if self.is_updating() {
                    return Task::none();
                }
                match result {
                    Ok(Some(info)) => return self.update_found(info),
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

            AppMessage::UpdateInstalled(result) => {
                self.update_installed(result);
                Task::none()
            }

            AppMessage::StylesheetPicked(file) => {
                self.stylesheet_picked(file);
                Task::none()
            }

            AppMessage::StylesheetRead(css) => {
                self.stylesheet_read(css.as_deref());
                Task::none()
            }

            AppMessage::DownloadsDirPicked(path_opt) => {
                let Some(path) = path_opt else {
                    return Task::none();
                };
                self.ui.config.downloads.directory = Some(path.to_string_lossy().into_owned());
                self.persist_config();
                let dl = self.services.downloads.clone();
                Task::perform(
                    async move {
                        dl.set_directory(path)
                            .await
                            .map(|()| "Updated downloads folder".to_owned())
                            .map_err(|e| format!("Could not change the downloads folder. {e}"))
                    },
                    |result| AppMessage::MutationFinished {
                        result,
                        refresh_page: false,
                    },
                )
            }

            AppMessage::CardDrawn {
                turn,
                picture,
                small,
            } => self.card_drawn(turn, picture, small),
            AppMessage::CardReady { turn, shown } => self.card_ready(turn, shown),
            AppMessage::CardCopied(copied) => self.card_copied(copied),
            AppMessage::CardSaved(saved) => self.card_saved(saved),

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
        // What someone does closes an open menu, and what happens by itself does not
        if !matches!(
            msg,
            UiMessage::OpenMenu(_)
                | UiMessage::MenuShowPlaylists(_)
                | UiMessage::MenuFilterPlaylists(_)
                | UiMessage::MenuPressSelected
                | UiMessage::LoadPictures(_)
                | UiMessage::NearTheEnd
                | UiMessage::Hint(_)
                | UiMessage::LightPage(_)
                | UiMessage::Noop
        ) {
            self.ui.menu = None;
        }

        match msg {
            // -- Navigation & Chrome --
            UiMessage::Navigate(route) => self.navigate_to(route, true),

            UiMessage::OpenBrowse(target) => {
                let close = self.close_stage();
                Task::batch([close, self.navigate_to(Route::Browse { target }, true)])
            }

            UiMessage::SelectChip(target) => {
                if self.ui.route.is_home() && is_home_id(&target.id) {
                    return self.pick_home_chip(target);
                }
                let route = if matches!(self.ui.route, Route::Search { .. }) {
                    Route::Search {
                        query: target.id,
                        params: target.params,
                    }
                } else if is_home_id(&target.id) && target.params.is_none() {
                    Route::Home
                } else if target.id == "FEmusic_explore" && target.params.is_none() {
                    Route::Explore
                } else {
                    Route::Browse { target }
                };
                self.navigate_to(route, true)
            }

            UiMessage::GoBack => self.go_back(),
            UiMessage::GoForward => self.go_forward(),
            UiMessage::Hint(route) => self.get_ahead(route),
            UiMessage::LightPage(sleeve) => self.handle_light_page(sleeve),

            UiMessage::RefreshPage => {
                self.ui.images.clear_failures();
                self.refresh_current_route(true)
            }

            UiMessage::LoadPictures(urls) => {
                let mut tasks = Vec::new();
                for url in urls {
                    self.enqueue_image_fetch(url, &mut tasks);
                }
                batch_tasks(tasks)
            }

            UiMessage::LoadMorePage => self.load_more_current_page(),
            UiMessage::NearTheEnd => {
                if self.ui.config.downloads.offline_mode || self.ui.page_loading {
                    return Task::none();
                }
                self.load_more_current_page()
            }

            UiMessage::ToggleSidebarSlim => {
                self.ui.config.appearance.sidebar_slim = !self.ui.config.appearance.sidebar_slim;
                self.persist_config();
                Task::none()
            }

            UiMessage::ResizeSidebar(wanted) => {
                sidebar::resize(&mut self.ui.config.appearance, wanted);
                Task::none()
            }

            UiMessage::NudgeSidebar(by) => {
                sidebar::nudge(&mut self.ui.config.appearance, by);
                self.ui.config.appearance.widths_chosen = true;
                self.config_dirty = true;
                Task::none()
            }

            UiMessage::ResizePanel(wanted) => {
                side_panel::resize(&mut self.ui.config.appearance, wanted);
                Task::none()
            }

            UiMessage::PanesResized => {
                self.ui.config.appearance.widths_chosen = true;
                self.persist_config();
                Task::none()
            }

            UiMessage::SidebarSetTab(tab) => {
                self.ui.sidebar_library.tab = tab;
                self.ui.config.appearance.library_tab = tab;
                self.config_dirty = true;
                if self.ui.account.signed_in
                    && self.ui.sidebar_library.active_items().is_empty()
                    && !self.ui.sidebar_library.loading
                {
                    return self.fetch_sidebar_library_tab(tab, false);
                }
                Task::none()
            }

            UiMessage::SidebarToggleFilter => {
                self.ui.sidebar_library.filtering = !self.ui.sidebar_library.filtering;
                if self.ui.sidebar_library.filtering {
                    return operation::focus(widget::Id::new(sidebar::SIDEBAR_FILTER_INPUT_ID));
                }
                self.ui.sidebar_library.filter.clear();
                Task::none()
            }

            UiMessage::SidebarFilterChanged(value) => {
                self.ui.sidebar_library.filter = value;
                Task::none()
            }

            UiMessage::ToggleSidePanel => {
                self.ui.config.appearance.panel_open = !self.ui.config.appearance.panel_open;
                self.sync_audio_spectrum_and_video();
                self.persist_config();
                self.want_related()
            }

            UiMessage::SelectPanelTab(tab) => {
                self.ui.config.appearance.panel_tab = tab;
                self.ui.config.appearance.panel_open = true;
                self.sync_audio_spectrum_and_video();
                self.persist_config();
                self.want_related()
            }

            UiMessage::TogglePanelTab(tab) => {
                let look = &self.ui.config.appearance;
                if look.panel_open && look.panel_tab == tab {
                    self.handle_ui(UiMessage::ToggleSidePanel)
                } else {
                    self.handle_ui(UiMessage::SelectPanelTab(tab))
                }
            }

            UiMessage::OpenStage(true) => self.open_stage(),
            UiMessage::OpenStage(false) => self.close_stage(),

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
                    self.keeps_place = true;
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

            UiMessage::MiniplayerHovered(is_over) => {
                self.ui.miniplayer_hovered = is_over;
                Task::none()
            }

            UiMessage::MiniplayerDrag => {
                if let Some(id) = self.mini_window {
                    self.keeps_place = true;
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
                if input.trim() == ">" {
                    self.ui.search.input.clear();
                    self.ui.search.focused = false;
                    return self.handle_ui(UiMessage::OpenCommandPalette);
                }
                let query = input.trim().to_owned();
                self.ui.search.input = input;
                self.ui.search.focused = true;
                self.ui.search.chosen = None;
                if query.is_empty() || self.ui.config.downloads.offline_mode {
                    self.ui.search.suggestions.clear();
                    return Task::none();
                }
                // Not for every letter of someone who types on
                Task::perform(tokio::time::sleep(BETWEEN_LETTERS), move |()| {
                    AppMessage::SuggestFor(query.clone())
                })
            }

            UiMessage::SearchChoose(place) => {
                self.ui.search.chosen = place;
                Task::none()
            }

            UiMessage::SearchFocusChanged(focused) => {
                self.ui.search.focused = focused;
                self.ui.search.chosen = None;
                Task::none()
            }

            UiMessage::SearchSubmit => {
                let chosen = self.ui.search.chosen;
                let chosen = chosen.and_then(|place| suggested(&self.ui).get(place).copied());
                if let Some(pick) = chosen.map(Suggested::pick) {
                    return self.handle_ui(pick);
                }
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
                let leave = self.leave_search();
                Task::batch([leave, self.open_found(item)])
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
                    return self.start_playback(next.track, None, idx, pid, true, Upcoming::Known);
                }
                self.wait_for_next()
            }

            UiMessage::PreviousTrack => {
                let played = self.skips.played_at(self.ui.effective_position());
                match self.queue.step_prev(played) {
                    PrevAction::RestartCurrent => self.seek_to(self.skips.music_start()),
                    PrevAction::SwitchTo(idx) => {
                        if let Some(item) = self.queue.items.get(idx).cloned() {
                            let pid = self.queue.playlist_id.clone();
                            return self.start_playback(
                                item.track,
                                None,
                                Some(idx),
                                pid,
                                true,
                                Upcoming::Known,
                            );
                        }
                        Task::none()
                    }
                    PrevAction::None => Task::none(),
                }
            }

            UiMessage::ScrubPreview(secs) => {
                if secs.is_finite() {
                    self.ui.scrub_preview_secs = Some(secs.max(0.0));
                }
                Task::none()
            }

            UiMessage::SeekCommit(secs) => {
                self.ui.scrub_preview_secs = None;
                self.ui.seek_hover = None;
                self.seek_to(secs)
            }

            UiMessage::SetVolume(vol) => {
                let clamped = if vol.is_finite() {
                    vol.clamp(0.0, 1.0)
                } else {
                    self.ui.player.volume
                };
                self.ui.player.volume = clamped;
                if !self.ui.is_away() {
                    self.ui.config.window.last_volume = clamped;
                }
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

            UiMessage::ShowVolume(is_shown) => {
                self.ui.volume_popover_open = is_shown;
                Task::none()
            }

            UiMessage::SeekHover(second) => {
                self.ui.seek_hover = second;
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
            } => {
                self.ui.selection.start_at(&item);
                self.play_catalog_item(item, context_items, playlist_id)
            }

            UiMessage::WatchVideo {
                item,
                context_items,
                playlist_id,
                large,
            } => self.watch_video(item, context_items, playlist_id, large),

            UiMessage::PlayWatchEndpoint(ep) => self.play_watch_endpoint(ep, true),

            UiMessage::PlayCollection { shuffle } => self.play_current_collection(shuffle),

            UiMessage::PlayQueueIndex(idx) => {
                if let Some(qitem) = self.queue.items.get(idx).cloned() {
                    self.queue.current_index = Some(idx);
                    let pid = self.queue.playlist_id.clone();
                    return self.start_playback(
                        qitem.track,
                        None,
                        Some(idx),
                        pid,
                        true,
                        Upcoming::Known,
                    );
                }
                Task::none()
            }

            UiMessage::PlayNextItem(item) => {
                if song_id(&item).is_none() {
                    return self.queue_list(item, true);
                }
                let message = format!("Playing next: {}", item.title);
                self.put_in_queue(&item, message, QueueManager::play_next)
            }

            UiMessage::AddToQueueItem(item) => {
                if song_id(&item).is_none() {
                    return self.queue_list(item, false);
                }
                let message = format!("Added to queue: {}", item.title);
                self.put_in_queue(&item, message, QueueManager::add_to_queue)
            }

            UiMessage::QueueMoveItem { from, to } => {
                if self.queue.move_item(from, to) {
                    self.sync_queue_to_ui();
                    return self.push_integration_snapshot();
                }
                Task::none()
            }

            UiMessage::QueueGoTo(place) => {
                self.ui.queue_at = Some(place);
                Task::none()
            }

            UiMessage::QueueRemoveIndex(idx) => {
                if self.queue.remove_item(idx).is_some() {
                    self.sync_queue_to_ui();
                    return self.push_integration_snapshot();
                }
                Task::none()
            }

            UiMessage::SaveQueueAsPlaylist => {
                let from = self.queue.current_index.unwrap_or(0);
                let mut video_ids: Vec<String> = Vec::new();
                for item in self.queue.items.iter().skip(from) {
                    if item.is_automix {
                        break;
                    }
                    if !video_ids.contains(&item.track.id) {
                        video_ids.push(item.track.id.clone());
                    }
                }
                if video_ids.is_empty() {
                    self.push_info_toast("Nothing in the queue to save");
                    return Task::none();
                }
                if !self.require_signed_in_toast("save playlists") {
                    return Task::none();
                }
                self.handle_ui(UiMessage::OpenCreatePlaylistModal(video_ids))
            }

            // -- Dragging Songs --
            UiMessage::DragStart { item, from } => {
                self.ui.search.focused = false;
                let mut items = vec![item];
                if from.is_none() && self.ui.selection.has(&items[0]) {
                    items = self.ui.selected_songs().into_iter().cloned().collect();
                }
                self.ui.drag = Some(Drag::new(items, from));
                Task::none()
            }

            UiMessage::DragOver(target) => {
                if let Some(drag) = self.ui.drag.as_mut() {
                    drag.over = target;
                }
                Task::none()
            }

            UiMessage::DragDrop(target) => match self.ui.drag.take().zip(target) {
                Some((drag, target)) => self.drop_song(drag, target),
                None => Task::none(),
            },

            UiMessage::QueueClearUpcoming => {
                if self.queue.clear_upcoming() == 0 {
                    return Task::none();
                }
                // Nor does the rest of the list come
                self.growth.queue += 1;
                self.growth.token = None;
                self.growth.loading = false;
                self.sync_queue_to_ui();
                self.push_info_toast("Cleared the queue");
                self.push_integration_snapshot()
            }

            UiMessage::StartRadio(ep) => self.play_watch_endpoint(ep, true),

            UiMessage::ToggleVideo => {
                // While someone reads along, this brings the video back
                let show = self.ui.stage.reading || !self.ui.shows_video();
                self.ui.stage.reading = false;
                self.ui.config.playback.show_video_by_default = show;
                self.persist_config();
                self.sync_audio_spectrum_and_video();
                self.fetch_video_if_missing()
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

            UiMessage::OpenCreatePlaylistModal(video_ids) => {
                if !self.require_signed_in_toast("use playlists") {
                    return Task::none();
                }
                self.ui.modal = Some(ModalKind::CreatePlaylist {
                    title: String::new(),
                    description: String::new(),
                    privacy: Privacy::Private,
                    video_ids,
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
                if !self.require_signed_in_toast("use playlists") {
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
                if !self.require_signed_in_toast("use playlists") {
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
                let question = format!("Delete {title}?");
                self.pending_confirm = Some(PendingConfirm::DeletePlaylist { playlist_id, title });
                self.ui.modal = Some(ModalKind::Confirm {
                    title: question,
                    body: "This removes the playlist from your YouTube Music account. It cannot be undone."
                        .to_owned(),
                    confirm_label: "Delete playlist".to_owned(),
                    danger: true,
                });
                Task::none()
            }

            UiMessage::RemoveFromCurrentPlaylist(songs) => {
                if !self.require_signed_in_toast("use playlists") {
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
                if let Some(page) = self.ui.current_page.as_mut() {
                    for (video_id, set_video_id) in &songs {
                        page.take_out(video_id, set_video_id);
                    }
                }
                self.ui.selection.clear();
                let client = self.services.client.clone();
                Task::perform(
                    async move {
                        let result = client
                            .remove_from_playlist(&pid, &songs)
                            .await
                            .map(|()| "Removed from this playlist".to_owned())
                            .map_err(|error| format!("Could not remove it. {error}"));
                        (pid, result)
                    },
                    |(playlist_id, result)| AppMessage::PlaylistEdited {
                        playlist_id,
                        result,
                    },
                )
            }

            UiMessage::PickSong { key, range } => {
                let shown = self.shown_keys();
                self.ui.selection.pick(&key, range, &shown);
                Task::none()
            }

            UiMessage::PickSongs(keys) => {
                self.ui.selection.pick_all(keys);
                Task::none()
            }

            UiMessage::GoToSong { key, range } => {
                let shown = self.shown_keys();
                self.ui.selection.go_to(&key, range, &shown);
                Task::none()
            }

            UiMessage::PointAtSong(key) => {
                self.ui.selection.point_at(key);
                Task::none()
            }

            UiMessage::OpenSongMenu(item) => {
                if !self.ui.selection.has(&item) {
                    self.ui.selection.go_to(&item.key, false, &[]);
                }
                self.handle_ui(UiMessage::OpenMenu(MenuAbout::Item(item)))
            }

            UiMessage::ScrollBy(id, by) => {
                let way = AbsoluteOffset { x: 0.0, y: by };
                operation::scroll_by(widget::Id::new(id), way)
            }

            UiMessage::QueueSongs { items, next } => self.queue_songs(&items, next),

            UiMessage::DownloadSongs(items) => self.download_songs(&items),

            UiMessage::LikeSongs(items) => self.like_songs(&items),

            // -- Collection & Track Table --
            UiMessage::CollectionFilterChanged(filter) => {
                self.ui.collection.filter = filter;
                self.load_the_rest()
            }

            UiMessage::CollectionAbout(open) => {
                self.ui.collection.about_open = open;
                Task::none()
            }

            UiMessage::CollectionAway(is_away) => {
                self.ui.collection.is_away = is_away;
                // The field for the filter is somewhere else now
                if self.ui.collection.filtering {
                    return operation::focus(widget::Id::new(COLLECTION_FILTER_INPUT_ID));
                }
                Task::none()
            }

            UiMessage::CollectionFilterOpened(open) => {
                self.ui.collection.filtering = open;
                if open {
                    return operation::focus(widget::Id::new(COLLECTION_FILTER_INPUT_ID));
                }
                self.ui.collection.filter.clear();
                Task::none()
            }

            UiMessage::CollectionSortClicked(clicked) => {
                let (sort, dir) =
                    TrackSort::next_state(self.ui.collection.sort, self.ui.collection.dir, clicked);
                self.ui.collection.sort = sort;
                self.ui.collection.dir = dir;
                self.load_the_rest()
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
                    self.ui.lyrics.recall();
                    return self.seek_to(target);
                }
                Task::none()
            }

            UiMessage::LyricsShift(later) => {
                let new_offset = nudge_offset_wide(self.ui.lyrics.offset_secs, -later);
                self.apply_lyrics_offset(new_offset);
                Task::none()
            }

            UiMessage::LyricsResetOffset => {
                self.apply_lyrics_offset(0.0);
                self.push_info_toast("Lyric timing reset");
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
                    let before = self.ui.lyrics.offset_secs;
                    let was_unsure = self.ui.lyrics.lyrics.as_ref().is_some_and(|l| l.unsure);
                    if let Some(lyrics) = self.ui.lyrics.lyrics.as_mut() {
                        lyrics.unsure = false;
                    }
                    self.apply_lyrics_offset(new_offset);
                    if let Some(video_id) = self.ui.lyrics.video_id.clone() {
                        self.push_action_toast(
                            "Lyrics lined up with the video",
                            "Undo",
                            ToastActionKind::ShiftLyricsBack {
                                video_id,
                                offset_secs: before,
                                was_unsure,
                            },
                        );
                    }
                }
                Task::none()
            }

            UiMessage::MakeCard(line) => self.make_card(line),
            UiMessage::PickCardLine(line) => {
                if let Some(card) = self.ui.card.as_mut() {
                    card.pick(line);
                }
                self.draw_card()
            }
            UiMessage::LookOfCard(look) => {
                if let Some(card) = self.ui.card.as_mut() {
                    card.look = look;
                }
                self.draw_card()
            }
            UiMessage::CopyCard => self.copy_card(),
            UiMessage::SaveCard => self.save_card(),
            UiMessage::CloseCard => {
                self.ui.card = None;
                Task::none()
            }

            // -- Sound Panel, EQ, A–B Loop & Sleep Timer --
            UiMessage::ToggleSoundPanel => {
                self.ui.sound.open = !self.ui.sound.open && !self.has_just_left_popovers();
                self.sync_audio_spectrum_and_video();
                Task::none()
            }

            UiMessage::LeavePopovers => {
                self.ui.sound.open = false;
                self.ui.volume_popover_open = false;
                let left = Some(Instant::now());
                if self.ui.cast.open {
                    self.cast.left = left;
                    self.close_devices();
                } else {
                    self.left_popovers = left;
                }
                self.sync_audio_spectrum_and_video();
                Task::none()
            }

            UiMessage::LookForYouTube => {
                self.looks_for_youtube = false;
                self.look_for_youtube()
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

            UiMessage::ResetEq => {
                self.ui.config.sound.gains = [0.0; 10];
                self.send_sound_settings();
                self.persist_config();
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
                let name = self.ui.sound.new_preset_name.trim();
                let name: String = name.chars().take(32).collect();
                let of_that_name =
                    |preset: &&EqPreset| preset.name.to_lowercase() == name.to_lowercase();
                // One of the own is replaced
                let known = self.ui.sound.presets.iter().find(of_that_name);
                if name.is_empty() || known.is_some_and(|preset| !preset.custom) {
                    self.push_info_toast("Pick a new name for this preset");
                    return Task::none();
                }
                let id = known.map(|preset| preset.id.clone());
                let id = id
                    .unwrap_or_else(|| format!("custom-{}", chrono::Utc::now().timestamp_millis()));
                let preset = EqPreset {
                    id,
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
                        self.push_info_toast(format!("Saved preset {name}"));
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

            UiMessage::PickSpeed(speed) => {
                self.ui.config.sound.speed = speed;
                self.send_sound_settings();
                self.persist_config();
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

            UiMessage::ToggleSpeakerFill(on) => {
                self.ui.config.sound.speaker_fill = on;
                self.send_sound_settings();
                self.persist_config();
                Task::none()
            }

            UiMessage::LoopSetA => {
                if self.can_loop() {
                    let pos = self.ui.effective_position();
                    self.ab_loop.set_a(pos);
                    self.sync_ab_loop();
                    self.push_info_toast(format!("Loop start set at {}", clock(pos)));
                }
                Task::none()
            }

            UiMessage::LoopSetB => {
                if !self.can_loop() {
                    return Task::none();
                }
                let pos = self.ui.effective_position();
                if !self.ab_loop.set_b(pos, Instant::now()) {
                    self.push_info_toast("Loop end must be after loop start");
                    return Task::none();
                }
                self.sync_ab_loop();
                let start = self.ab_loop.a.unwrap_or(0.0);
                self.push_info_toast(format!("Looping {} to {}", clock(start), clock(pos)));
                self.seek_to(start)
            }

            UiMessage::LoopClear => {
                if self.ab_loop.a.is_some() || self.ab_loop.b.is_some() {
                    self.push_info_toast("Loop cleared");
                }
                self.ab_loop.clear();
                self.sync_ab_loop();
                Task::none()
            }

            UiMessage::SleepSetMinutes(mins) => {
                self.restore_sleep_saved_volume();
                let now = Instant::now();
                self.sleep.start_minutes(u64::from(mins), now);
                self.ui.sound.sleep_left = self.sleep.minutes_left(now);
                self.ui.sound.sleep_end_of_track = false;
                self.push_info_toast(format!("The music stops in {mins} minutes"));
                Task::none()
            }

            UiMessage::SleepSetEndOfTrack => {
                self.restore_sleep_saved_volume();
                self.sleep.start_after_track();
                self.ui.sound.sleep_left = None;
                self.ui.sound.sleep_end_of_track = true;
                self.push_info_toast("The music stops after this track");
                self.prepare_next()
            }

            UiMessage::SleepCancel => {
                self.restore_sleep_saved_volume();
                self.ui.sound.sleep_left = None;
                self.ui.sound.sleep_end_of_track = false;
                Task::none()
            }

            // -- Stage --
            UiMessage::StageToggleLyrics => {
                if self.ui.stage.has_words {
                    let words = !self.ui.stage_words();
                    self.ui.stage.words = words;
                    self.ui.stage.reading = words && self.ui.shows_video();
                    self.sync_audio_spectrum_and_video();
                }
                Task::none()
            }

            UiMessage::StageToggleQueueDrawer => {
                let queue = &mut self.ui.stage.queue;
                queue.want(!queue.is_wanted());
                Task::none()
            }

            UiMessage::StageLeft => self.leave_look(),

            UiMessage::StageArrived => {
                self.ui.stage.crossing = Crossing::default();
                Task::none()
            }

            UiMessage::StageToggleRecord => {
                self.ui.config.appearance.record = !self.ui.config.appearance.record;
                self.persist_config();
                Task::none()
            }

            UiMessage::StageToggleFull => {
                if self.ui.player.track.is_none() {
                    return Task::none();
                }
                let open = if self.ui.stage.open {
                    Task::none()
                } else {
                    self.open_stage()
                };
                self.ui.stage.crossing = Crossing::default();
                let full = !self.ui.stage.full;
                Task::batch([open, self.fill_screen(full)])
            }

            UiMessage::StageToggleSizes => {
                self.ui.stage.choosing = !self.ui.stage.choosing;
                Task::none()
            }

            UiMessage::StagePressVideo => {
                const SECOND_CLICK: Duration = Duration::from_millis(220);
                self.video_presses += 1;
                let press = self.video_presses;
                Task::perform(tokio::time::sleep(SECOND_CLICK), move |()| {
                    AppMessage::VideoPressed(press)
                })
            }

            UiMessage::StageDoublePressVideo => {
                /// The first of two slow clicks has done its work already.
                const SLOW: Duration = Duration::from_millis(300);
                self.video_presses += 1;
                let undo = match self.video_pressed.take() {
                    Some(at) if at.elapsed() < SLOW => self.toggle_play_pause(),
                    _ => Task::none(),
                };
                Task::batch([undo, self.handle_ui(UiMessage::StageToggleFull)])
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
                self.ui.config.appearance.podcasts_counted = include;
                self.config_dirty = true;
                self.load_listening_stats()
            }

            // -- Downloads & Offline Mode --
            UiMessage::DownloadTrack(item) => {
                if self.ui.config.downloads.offline_mode {
                    self.push_error_toast("Turn off Offline mode to download");
                    return Task::none();
                }
                let Some(req) = download_track_request_from_item(&item) else {
                    self.push_error_toast("This track cannot be downloaded");
                    return Task::none();
                };
                if self.ui.is_track_downloaded(&req.video_id) {
                    self.push_info_toast("Already downloaded");
                    return Task::none();
                }
                match self.services.downloads.enqueue_track(req) {
                    Ok(()) => self.push_info_toast(format!("Downloading {}", item.title)),
                    Err(err) => self.push_error_toast(format!("Could not download. {err}")),
                }
                Task::none()
            }

            UiMessage::DownloadCurrentCollection => self.download_current_collection(),

            UiMessage::DownloadCollection(item) => self.download_collection(&item),

            UiMessage::RetryDownload(video_id) => {
                self.services.downloads.retry(&video_id);
                Task::none()
            }

            UiMessage::RevealDownload(video_id) => {
                let Some(file) = self.services.downloads.resolve_local_file(&video_id) else {
                    self.push_error_toast("File not found on disk");
                    return Task::none();
                };
                Task::perform(services::reveal(file), |_| AppMessage::Ui(UiMessage::Noop))
            }

            UiMessage::ToggleSongInLibrary(item) => self.toggle_song_in_library(item),

            UiMessage::RemoveDownloadedTrack(video_id) => {
                let dl = self.services.downloads.clone();
                Task::perform(
                    async move {
                        dl.remove_track(&video_id)
                            .await
                            .map(|()| "Removed download".to_owned())
                            .map_err(|e| format!("Could not remove the download. {e}"))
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
                    title: format!("Remove {title} from downloads?"),
                    body: "Deletes downloaded audio files that are not used by any other saved download."
                        .to_owned(),
                    confirm_label: "Remove download".to_owned(),
                    danger: true,
                });
                Task::none()
            }

            UiMessage::CancelDownloadTrack(video_id) => {
                self.services.downloads.cancel_track(&video_id);
                Task::none()
            }

            UiMessage::CancelDownloadCollection(collection_id) => {
                self.growing_downloads.remove(&collection_id);
                self.services.downloads.cancel_collection(&collection_id);
                self.push_info_toast("Cancelled downloads");
                Task::none()
            }

            UiMessage::CancelAllDownloads => {
                self.growing_downloads.clear();
                self.services.downloads.cancel_all();
                self.push_info_toast("Cancelled downloads");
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
                    self.push_error_toast(format!("Could not open the folder. {err}"));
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
                self.forget_next();
                self.ui.images.clear_failures();
                self.services.client.set_offline(offline);
                self.persist_config();
                self.push_info_toast(if offline {
                    "Offline mode on"
                } else {
                    "Offline mode off"
                });
                if offline {
                    return self.leave_devices();
                }
                if self.ui.page_error.is_some() || self.ui.current_page.is_none() {
                    return self.refresh_current_route(true);
                }
                Task::none()
            }

            UiMessage::TogglePreferDownloaded(prefer) => {
                self.ui.config.downloads.prefer_downloaded = prefer;
                self.forget_next();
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
                self.close_site();
                self.sign_out()
            }

            UiMessage::SwitchAccount(identity) => self.switch_account(identity),

            UiMessage::OpenSite => self.open_site(),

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
                self.start_at_the_top();
                Task::none()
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
                self.forget_next();
                self.persist_config();
                Task::none()
            }

            UiMessage::SetVideoQuality(q) => {
                self.ui.config.quality.video = q;
                self.video_ceiling = None;
                self.persist_config();
                let before = self.ui.player.stream_video_quality.clone();
                let video = self.video_source();
                if video.is_some() && self.ui.player.stream_video_quality != before {
                    self.send_video(video);
                }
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

            UiMessage::SetCrossfade(secs) => {
                self.ui.config.playback.crossfade_secs = secs;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleSkipNonMusic(on) => {
                self.ui.config.playback.skip_non_music = on;
                self.forget_next();
                self.persist_config();
                self.want_marks()
            }

            UiMessage::ToggleHideToTray(on) => {
                self.ui.config.playback.hide_to_tray_on_close = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::ToggleStartOnBoot(on) => {
                let in_tray = self.ui.config.playback.start_in_tray;
                match IntegrationManager::sync_autostart(on, in_tray) {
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

            UiMessage::ToggleStartInTray(on) => {
                match IntegrationManager::sync_autostart(true, on) {
                    Ok(()) => {
                        self.ui.config.playback.start_in_tray = on;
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

            UiMessage::SetZoom(percent) => {
                self.ui.config.appearance.zoom = percent.clamp(50, 200);
                self.persist_config();
                // The same window has room for more or less now
                let Some(id) = self.main_window else {
                    return Task::none();
                };
                window::size(id).map(move |size| AppMessage::WindowResized(id, size))
            }

            UiMessage::ToggleProgressInTaskbar(on) => {
                self.ui.config.playback.progress_in_taskbar = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::SetLastFmPercent(percent) => {
                self.ui.config.integrations.lastfm_percent = percent.clamp(50, 95);
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::DiscordTryAgain => {
                self.services.integrations.try_discord_again();
                Task::none()
            }

            UiMessage::AskClearDownloads => {
                let count = self.ui.downloads.tracks.len();
                let tracks = if count == 1 { "track" } else { "tracks" };
                let size = format_bytes(self.ui.downloads.total_bytes);
                self.pending_confirm = Some(PendingConfirm::ClearDownloads);
                self.ui.modal = Some(ModalKind::Confirm {
                    title: "Clear all downloads?".to_owned(),
                    body: format!(
                        "Deletes {count} downloaded {tracks} ({size}) from this computer."
                    ),
                    confirm_label: "Clear all".to_owned(),
                    danger: true,
                });
                Task::none()
            }

            UiMessage::LookForDownloadHelper => {
                let downloads = self.services.downloads.clone();
                let look = async move {
                    downloads.detect_engine().await;
                };
                Task::perform(look, |()| AppMessage::Ui(UiMessage::Noop))
            }

            UiMessage::ReloadPlayer => self.reload_player(),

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
                self.services.integrations.set_lastfm_session(None);
                self.pending_lastfm_token = None;
                self.ui.integrations.lastfm_connected = false;
                self.ui.integrations.lastfm_auth_pending = false;
                self.ui.integrations.lastfm_err = None;
                self.ui.config.integrations.lastfm_username = None;
                self.ui.config.integrations.lastfm_enabled = false;
                self.persist_config();
                self.push_info_toast("Signed out of Last.fm");
                self.apply_integrations_config()
            }

            UiMessage::ToggleCompanionServer(on) => {
                self.ui.config.integrations.companion_server = on;
                self.persist_config();
                let accepting = self.accept_companions(false);
                Task::batch([accepting, self.apply_integrations_config()])
            }

            UiMessage::AcceptCompanions(on) => self.accept_companions(on),

            UiMessage::ToggleOtherDevices(on) => self.use_other_devices(on),
            UiMessage::ToggleDevices => self.toggle_devices(),
            UiMessage::PlayOn(id) => self.play_on(id.as_deref()),

            UiMessage::ToggleCompanionWebPages(on) => {
                self.ui.config.integrations.companion_web_pages = on;
                self.persist_config();
                self.apply_integrations_config()
            }

            UiMessage::CompanionRevokeApp(app_id) => {
                self.services.integrations.revoke_companion_app(&app_id);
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

            UiMessage::ToggleStylesheet(on) => {
                self.toggle_stylesheet(on);
                Task::none()
            }

            UiMessage::ChooseStylesheet => self.choose_stylesheet(),

            UiMessage::ToggleWithoutCard(on) => {
                self.ui.config.appearance.without_card = on;
                self.persist_config();
                Task::none()
            }

            UiMessage::InstallUpdate => self.install_update(),

            UiMessage::ToggleInstallUpdates(on) => self.toggle_install_updates(on),

            UiMessage::RestartApp => self.start_again(),

            UiMessage::CheckForUpdatesNow => {
                if self.ui.config.downloads.offline_mode {
                    self.ui.integrations.update_status =
                        Some("Turn off Offline mode to check for updates.".to_owned());
                    return Task::none();
                }
                self.ui.integrations.update_checking = true;
                self.ui.integrations.update_status = None;
                self.look_for_updates()
            }

            // -- Overlays, Context Menu, Modals, Palette, Toasts --
            UiMessage::OpenMenu(about) => {
                let below = self.ui.menu_spot.take();
                let below = below.filter(|_| matches!(about, MenuAbout::Account));
                let about = self.menu_of_selection(about);
                self.ui.menu = Some(MenuState {
                    about,
                    anchor: below.unwrap_or_else(|| self.ui.pointer.get()),
                    selected: None,
                    playlists: None,
                });
                Task::none()
            }

            UiMessage::CloseMenu => Task::none(),

            UiMessage::MenuShowPlaylists(show) => self.show_playlists_in_menu(show),

            UiMessage::MenuFilterPlaylists(filter) => {
                if let Some(open) = self.ui.menu.as_mut()
                    && let Some(playlists) = open.playlists.as_mut()
                {
                    playlists.filter = filter;
                    open.selected = None;
                }
                Task::none()
            }

            UiMessage::MenuPressSelected => self.press_in_menu(),

            UiMessage::AddToPlaylist {
                playlist_id,
                title,
                video_ids,
            } => {
                let addition = PlaylistAddition {
                    playlist_id,
                    title,
                    video_ids,
                };
                self.add_to_playlist(addition, false)
            }

            UiMessage::CopyLink(link) => {
                self.push_info_toast("Link copied");
                clipboard::write(link)
            }

            UiMessage::CopyLyricLine(line) => {
                self.push_info_toast("Line copied");
                clipboard::write(line)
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

            UiMessage::ModalPlaylistPrivacyChanged(choice) => {
                if let Some(ModalKind::CreatePlaylist { privacy, .. }) = self.ui.modal.as_mut() {
                    *privacy = choice;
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
                let (cmds, _) = matching_commands(&self.ui);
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
                let (cmds, _) = matching_commands(&self.ui);
                self.ui.command_palette_selected_id = cmds.first().map(|c| c.id.clone());
                iced::advanced::widget::operate(RevealSelectedCommand::default())
            }

            UiMessage::CommandPaletteHover(cmd_id) => {
                self.ui.command_palette_selected_id = Some(cmd_id);
                Task::none()
            }

            UiMessage::CommandPaletteRun(cmd_id) => {
                let (cmds, _) = matching_commands(&self.ui);
                let command = cmds.into_iter().find(|c| c.id == cmd_id);
                self.ui.command_palette_open = false;
                self.ui.command_palette_query.clear();
                let Some(command) = command else {
                    return Task::none();
                };
                let close = if command.is_behind_stage {
                    self.close_stage()
                } else {
                    Task::none()
                };
                let message = self.done_from_palette(&command.action);
                let run = self.handle_ui(command.action);
                if let Some(message) = message {
                    self.push_info_toast(message);
                }
                Task::batch([close, run])
            }

            UiMessage::ToggleShortcutSheet => {
                self.ui.shortcut_sheet_open = !self.ui.shortcut_sheet_open;
                Task::none()
            }

            UiMessage::ToastAction(id) => {
                let action = self.toast_actions.remove(&id);
                self.remove_toast(id);
                match action {
                    Some(ToastActionKind::Navigate(route)) => self.navigate_to(route, true),
                    Some(ToastActionKind::AddAgain(addition)) => {
                        self.add_to_playlist(addition, true)
                    }
                    Some(ToastActionKind::ShiftLyricsBack {
                        video_id,
                        offset_secs,
                        was_unsure,
                    }) => {
                        if self.ui.lyrics.video_id.as_ref() == Some(&video_id) {
                            if let Some(lyrics) = self.ui.lyrics.lyrics.as_mut() {
                                lyrics.unsure = was_unsure;
                            }
                            self.apply_lyrics_offset(offset_secs);
                        }
                        Task::none()
                    }
                    Some(ToastActionKind::OpenSignIn) => self.handle_ui(UiMessage::OpenSignInModal),
                    Some(ToastActionKind::Restart) => self.start_again(),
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
        // iced closes no window that is not there yet, so one that nobody wants any more goes now
        let is_mini = self.ui.miniplayer_open && Some(id) == self.mini_window;
        if !is_mini && Some(id) != self.main_window {
            return if self.leaving.contains(&id) {
                Task::none()
            } else {
                window::close(id)
            };
        }
        if self.verify_dir.is_some() {
            if Some(id) == self.main_window && !self.verify_started {
                self.verify_started = true;
                return schedule_verify_step(0, 350);
            }
            if Some(id) == self.mini_window {
                return schedule_verify_step(7, 350);
            }
        }
        let place = bring_back(id);
        #[cfg(windows)]
        if Some(id) == self.main_window {
            let native = window::run(id, native_window).and_then(Task::done);
            return Task::batch([place, native.map(AppMessage::NativeWindow)]);
        }
        place
    }

    fn handle_window_close_requested(&mut self, id: window::Id) -> Task<AppMessage> {
        if self.leaving.contains(&id) {
            return Task::none();
        }

        if self.ui.miniplayer_open && Some(id) == self.mini_window {
            return self.show_main_window();
        }

        if Some(id) == self.main_window {
            if self.ui.config.playback.hide_to_tray_on_close
                && self.ui.integrations.tray_err.is_none()
                && self.verify_dir.is_none()
                && !self.closing_app
            {
                return self.hide_main_window(id);
            }
            return self.begin_shutdown();
        }

        window::close(id)
    }

    /// What a script or a key of the desktop asks for.
    fn obey(&mut self, command: Command) -> Task<AppMessage> {
        let has_tray = self.ui.integrations.tray_err.is_none();
        let event = match command {
            Command::ToggleWindow => {
                let Some(id) = self.main_window.filter(|id| self.is_in_front(*id)) else {
                    return self.show_main_window();
                };
                self.in_front = None;
                if has_tray {
                    return self.hide_main_window(id);
                }
                return window::minimize(id, true);
            }
            Command::Miniplayer => {
                if self.ui.miniplayer_open && self.mini_from_tray && has_tray {
                    self.ui.miniplayer_open = false;
                    self.sync_audio_spectrum_and_video();
                    return self.mini_window.map_or_else(Task::none, window::close);
                }
                return self.toggle_miniplayer();
            }
            Command::StartHidden => return Task::none(),
            Command::Like => IntegrationEvent::ToggleLike,
            Command::PlayPause => IntegrationEvent::TogglePlayPause,
            Command::Next => IntegrationEvent::Next,
            Command::Previous => IntegrationEvent::Previous,
        };
        self.handle_integration_event(event)
    }

    fn is_in_front(&self, id: window::Id) -> bool {
        self.in_front.is_some_and(|(last, lost)| {
            last == id && lost.is_none_or(|lost| lost.elapsed() < KEY_TAKES)
        })
    }

    /// Opens the window if the app started without one and there is no tray to find it in.
    fn wait_for_tray(&mut self) -> Task<AppMessage> {
        let is_seen = self.main_window.or(self.mini_window).is_some();
        if is_seen || self.ui.integrations.tray_err.is_none() {
            self.tray_looks = 0;
        }
        match self.tray_looks {
            0 => Task::none(),
            1 => self.show_main_window(),
            _ => {
                self.tray_looks -= 1;
                let later = tokio::time::sleep(BETWEEN_TRAY_LOOKS);
                Task::perform(later, |()| AppMessage::LookForTray)
            }
        }
    }

    fn hide_main_window(&mut self, id: window::Id) -> Task<AppMessage> {
        self.persist_config();
        self.main_window = None;
        self.sync_audio_spectrum_and_video();
        self.leaving.push(id);
        self.close_leaving()
    }

    /// Brings the window to the front, or back from the tray or the miniplayer.
    fn show_main_window(&mut self) -> Task<AppMessage> {
        let mut tasks = Vec::new();
        let mini = self.mini_window.filter(|_| self.ui.miniplayer_open);
        self.ui.miniplayer_open = false;
        if let Some(id) = self.main_window {
            if !self.leaving.is_empty() {
                // It is taking over from the miniplayer already
                return Task::none();
            }
            // Wayland lets no window come to the front by itself, but a new one is in front
            if !self.ui.is_wayland {
                tasks.extend(mini.map(window::close));
                tasks.extend([window::minimize(id, false), window::gain_focus(id)]);
                return Task::batch(tasks);
            }
            tasks.push(self.hide_main_window(id));
        }
        let saved = &self.ui.config.window;
        let size = Size::new(
            saved.width.clamp(560.0, 3840.0),
            saved.height.clamp(420.0, 2160.0),
        );
        let (id, opened) = window::open(window::Settings {
            position: placed(self.main_at),
            ..main_window_settings(size, saved.maximized)
        });
        self.main_window = Some(id);
        self.keeps_place = false;
        // What it stood in for may have been full screen or on the way there
        self.ui.stage.full = false;
        self.ui.stage.crossing = Crossing::default();
        self.sync_audio_spectrum_and_video();
        tasks.push(self.close_when_replaced(mini, id));
        tasks.push(opened.map(AppMessage::WindowOpened));
        Task::batch(tasks)
    }

    /// Keeps the old window until the new one is on screen, so that neither the desktop shows in between
    /// nor iced throws away all it has on the graphics card, as it does without any window.
    fn close_when_replaced(
        &mut self,
        old: Option<window::Id>,
        new: window::Id,
    ) -> Task<AppMessage> {
        let Some(old) = old else {
            self.ui.images.forget_ready();
            return Task::none();
        };
        self.leaving.push(old);
        // Whatever keeps the new one from being drawn, there are not two of them for long
        Task::perform(tokio::time::sleep(HANDS_OVER * 4), move |()| {
            AppMessage::WindowDrawn(new)
        })
    }

    fn close_leaving(&mut self) -> Task<AppMessage> {
        Task::batch(self.leaving.drain(..).map(window::close))
    }

    fn begin_shutdown(&mut self) -> Task<AppMessage> {
        self.closing_app = true;
        self.flush_pending_play_record();
        self.keep_place(0.0);
        self.persist_config();
        self.services.audio.send(AudioCommand::Stop);

        let mut tasks = Vec::new();
        if let Some(mini_id) = self.mini_window.take() {
            self.ui.miniplayer_open = false;
            tasks.push(window::close(mini_id));
        }

        self.cancel_active_signin();
        self.close_site();
        self.services.integrations.shutdown();
        // The device has to hear of it first
        let player = self.services.audio.play_on(None);
        tasks.push(match player.or(self.cast.starting.take()) {
            Some(player) => Task::future(player.end()).discard().chain(leave()),
            None => leave(),
        });
        batch_tasks(tasks)
    }

    fn handle_key_pressed(&mut self, key: Key, modifiers: Modifiers) -> Task<AppMessage> {
        self.stage_last_activity = Instant::now();
        self.ui.stage.resting = false;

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

        if self.ui.miniplayer_open {
            let action = match key.as_ref() {
                Key::Named(Named::Escape) => UiMessage::ToggleMiniplayer,
                Key::Named(Named::Space) if modifiers.is_empty() => UiMessage::TogglePlayPause,
                Key::Named(Named::ArrowRight) if modifiers.command() => UiMessage::NextTrack,
                Key::Named(Named::ArrowLeft) if modifiers.command() => UiMessage::PreviousTrack,
                Key::Character("m" | "M") if !modifiers.command() && !modifiers.alt() => {
                    UiMessage::ToggleMute
                }
                _ => return Task::none(),
            };
            return self.handle_ui(action);
        }

        // 2. Escape closes topmost active overlay layer
        if matches!(key, Key::Named(Named::Escape)) {
            if self.ui.drag.take().is_some() {
                return Task::none();
            }
            if let Some(open) = self.ui.menu.as_mut() {
                // The one beside it closes first
                if open.playlists.take().is_none() {
                    self.ui.menu = None;
                }
            } else if self.ui.command_palette_open {
                self.ui.command_palette_open = false;
                self.ui.command_palette_query.clear();
            } else if self.ui.shortcut_sheet_open {
                self.ui.shortcut_sheet_open = false;
            } else if self.ui.modal.is_some() {
                self.cancel_active_signin();
                self.ui.modal = None;
                self.pending_confirm = None;
            } else if self.ui.sound.open && self.ui.sound.saving_preset {
                self.ui.sound.saving_preset = false;
            } else if self.ui.sound.open {
                self.ui.sound.open = false;
                self.sync_audio_spectrum_and_video();
            } else if self.ui.cast.open {
                self.close_devices();
            } else if self.ui.card.is_some() {
                self.ui.card = None;
            } else if self.ui.volume_popover_open {
                self.ui.volume_popover_open = false;
            } else if self.ui.search.focused {
                self.ui.search.focused = false;
            } else if self.ui.stage.open && self.ui.stage.queue.is_wanted() {
                self.ui.stage.queue.want(false);
            } else if self.ui.stage.full {
                return self.fill_screen(false);
            } else if self.ui.stage.open {
                return self.close_stage();
            } else if !self.ui.selection.is_empty() {
                self.ui.selection.clear();
            } else if self.ui.collection.filtering {
                return self.handle_ui(UiMessage::CollectionFilterOpened(false));
            } else {
                self.ui.collection.filter.clear();
            }
            return Task::none();
        }

        // 3. Keys that also work while someone types
        if modifiers.command() {
            match key.as_ref() {
                Key::Character("k" | "K") => return self.focus_search(),
                Key::Character("p" | "P") => {
                    return self.handle_ui(if self.ui.command_palette_open {
                        UiMessage::CloseCommandPalette
                    } else {
                        UiMessage::OpenCommandPalette
                    });
                }
                // The songs of a collection, or else everything
                Key::Character("f" | "F") => {
                    if matches!(
                        self.ui.route,
                        Route::Library { .. } | Route::Downloads { .. }
                    ) {
                        let close = self.close_stage();
                        self.field_behind_stage = Some(COLLECTION_FILTER_INPUT_ID);
                        let field = widget::Id::new(COLLECTION_FILTER_INPUT_ID);
                        return Task::batch([close, operation::focus(field)]);
                    }
                    let is_collection = matches!(self.ui.route, Route::Browse { .. })
                        && self
                            .ui
                            .current_page
                            .as_ref()
                            .and_then(|page| page.header.as_ref())
                            .is_some_and(|header| header.kind.is_collection());
                    if !is_collection {
                        return self.focus_search();
                    }
                    let close = self.close_stage();
                    self.field_behind_stage = Some(COLLECTION_FILTER_INPUT_ID);
                    let filter = self.handle_ui(UiMessage::CollectionFilterOpened(true));
                    return Task::batch([close, filter]);
                }
                _ => {}
            }
        }

        if self.ui.command_palette_open
            && let Key::Named(arrow @ (Named::ArrowDown | Named::ArrowUp)) = key
        {
            let (cmds, _) = matching_commands(&self.ui);
            let by = if arrow == Named::ArrowDown { 1 } else { -1 };
            self.ui.command_palette_selected_id =
                next_command_id(&cmds, self.ui.command_palette_selected_id.as_deref(), by);
            return iced::advanced::widget::operate(RevealSelectedCommand::default());
        }

        if self.ui.menu.is_some() {
            return self.handle_menu_key(&key);
        }

        if self.ui.search.focused
            && let Key::Named(arrow @ (Named::ArrowDown | Named::ArrowUp)) = key
        {
            // One more than there are, for the box itself
            let places = suggested(&self.ui).len() + 1;
            let now = self.ui.search.chosen.map_or(0, |place| place + 1);
            let by = if arrow == Named::ArrowDown {
                1
            } else {
                places - 1
            };
            self.ui.search.chosen = ((now + by) % places).checked_sub(1);
            return Task::none();
        }

        // The button to copy it has the keyboard, as in Electron
        if self.ui.card.is_some() && matches!(key, Key::Named(Named::Enter)) {
            return self.handle_ui(UiMessage::CopyCard);
        }

        // 5. Ignore single-key shortcuts when a modal/palette/input overlay is active
        let overlay_input_active = self.ui.modal.is_some()
            || self.ui.command_palette_open
            || self.ui.shortcut_sheet_open
            || self.ui.card.is_some()
            || self.ui.sound.saving_preset
            || self.ui.search.focused;
        if overlay_input_active {
            return Task::none();
        }

        // A list that has the keyboard has taken its keys already
        let plain = !modifiers.command() && !modifiers.alt() && !modifiers.logo();
        let to = match key {
            Key::Named(Named::Tab) if modifiers.shift() => Some(To::Previous),
            Key::Named(Named::Tab) => Some(To::Next),
            _ => step(&key).map(To::Seen),
        };
        if let Some(to) = to.filter(|_| plain) {
            let then = AppMessage::Ui(UiMessage::Noop);
            return iced::advanced::widget::operate(to_list(to, then));
        }

        // Those that lead to what is behind the full screen player close it
        let (control, alt, shift) = (modifiers.command(), modifiers.alt(), modifiers.shift());
        let louder = |by: f32| (self.ui.player.volume + by).clamp(0.0, 1.0);
        let key = key.as_ref();
        match (control, alt, &key) {
            (true, false, Key::Named(Named::ArrowRight)) => {
                return self.handle_ui(UiMessage::NextTrack);
            }
            (true, false, Key::Named(Named::ArrowLeft)) => {
                return self.handle_ui(UiMessage::PreviousTrack);
            }
            (true, false, Key::Named(Named::ArrowUp)) => return self.set_volume(louder(0.05)),
            (true, false, Key::Named(Named::ArrowDown)) => return self.set_volume(louder(-0.05)),
            (true, false, Key::Character("a" | "A")) if !self.ui.stage.open => {
                let shown = self.shown_keys();
                self.ui.selection.pick_all(shown);
                return Task::none();
            }
            (true, false, Key::Character(",")) => {
                let tab = SettingsTab::General;
                return self.leave_stage(UiMessage::Navigate(Route::Settings { tab }));
            }
            (false, true, Key::Named(Named::ArrowLeft)) => {
                return self.leave_stage(UiMessage::GoBack);
            }
            (false, true, Key::Named(Named::ArrowRight)) => {
                return self.leave_stage(UiMessage::GoForward);
            }
            (false, true, Key::Named(Named::Home)) => {
                return self.leave_stage(UiMessage::Navigate(Route::Home));
            }
            (false, true, Key::Character("l" | "L")) => {
                return self.handle_ui(UiMessage::ToggleLikeCurrent);
            }
            _ => {}
        }
        if control || alt || modifiers.logo() {
            return Task::none();
        }

        match key {
            Key::Character("/") => self.focus_search(),
            Key::Named(Named::Space) | Key::Character(" ") => {
                self.handle_ui(UiMessage::TogglePlayPause)
            }
            Key::Character("m" | "M") if !shift => self.handle_ui(UiMessage::ToggleMute),
            Key::Character("s" | "S") if !shift => self.handle_ui(UiMessage::ToggleShuffle),
            Key::Character("r" | "R") if !shift => self.handle_ui(UiMessage::CycleRepeat),
            Key::Character("e" | "E") if !shift => self.handle_ui(UiMessage::ToggleSoundPanel),
            Key::Character("l" | "L") if !shift => self.handle_ui(if self.ui.stage.open {
                UiMessage::StageToggleLyrics
            } else {
                UiMessage::TogglePanelTab(PanelTab::Lyrics)
            }),
            Key::Character("q" | "Q") if !shift => {
                self.leave_stage(UiMessage::TogglePanelTab(PanelTab::Queue))
            }
            Key::Character("p" | "P") if !shift => {
                self.leave_stage(UiMessage::TogglePanelTab(PanelTab::Playing))
            }
            Key::Character("f" | "F") if shift => self.handle_ui(UiMessage::StageToggleFull),
            Key::Named(Named::F11) => self.handle_ui(UiMessage::StageToggleFull),
            Key::Character("f" | "F") => self.handle_ui(UiMessage::OpenStage(!self.ui.stage.open)),
            Key::Character("[") => self.handle_ui(UiMessage::LoopSetA),
            Key::Character("]") => self.handle_ui(UiMessage::LoopSetB),
            Key::Character("\\") => self.handle_ui(UiMessage::LoopClear),
            Key::Character("?") => self.handle_ui(UiMessage::ToggleShortcutSheet),
            Key::Named(arrow @ (Named::ArrowRight | Named::ArrowLeft)) if shift => {
                let step = if arrow == Named::ArrowLeft {
                    -10.0
                } else {
                    10.0
                };
                let to = self.ui.effective_position() + step;
                self.seek_to(to.min(self.ui.player.duration_secs).max(0.0))
            }
            _ => Task::none(),
        }
    }

    fn set_volume(&mut self, volume: f32) -> Task<AppMessage> {
        let _ = self.handle_ui(UiMessage::SetVolume(volume));
        self.handle_ui(UiMessage::CommitVolume)
    }

    /// For what is behind the full screen player.
    fn leave_stage(&mut self, then: UiMessage) -> Task<AppMessage> {
        let close = self.close_stage();
        Task::batch([close, self.handle_ui(then)])
    }

    fn focus_search(&mut self) -> Task<AppMessage> {
        let close = self.close_stage();
        self.ui.command_palette_open = false;
        self.ui.search.focused = true;
        self.ui.search.chosen = None;
        self.field_behind_stage = Some(SEARCH_INPUT_ID);
        let input = || widget::Id::new(SEARCH_INPUT_ID);
        Task::batch([
            close,
            operation::focus(input()),
            operation::select_all(input()),
        ])
    }

    fn open_stage(&mut self) -> Task<AppMessage> {
        if self.ui.player.track.is_none() {
            return Task::none();
        }
        self.ui.stage.open = true;
        self.ui.stage.resting = false;
        self.ui.stage.bars = 1.0;
        self.ui.stage.reading = false;
        self.ui.stage.choosing = false;
        self.ui.stage.queue = Slide::default();
        self.stage_last_activity = Instant::now();
        self.sync_audio_spectrum_and_video();
        let mut tasks = vec![self.cross()];
        self.enqueue_large_cover(&mut tasks);
        Task::batch(tasks)
    }

    fn close_stage(&mut self) -> Task<AppMessage> {
        if !self.ui.stage.open {
            return Task::none();
        }
        self.ui.stage.open = false;
        self.ui.stage.resting = false;
        self.sync_audio_spectrum_and_video();
        if self.ui.stage.full {
            // The window changes its size, and nothing would fit
            return self.fill_screen(false);
        }
        self.cross()
    }

    /// Goes over to the full screen player or back from it.
    fn cross(&mut self) -> Task<AppMessage> {
        self.field_behind_stage = None;
        let crossing = &mut self.ui.stage.crossing;
        if crossing.step == Step::Leaving {
            // Nobody has seen the other look yet
            crossing.step = Step::Still;
            return Task::none();
        }
        if self.main_window.is_none() || self.verify_dir.is_some() {
            return Task::none();
        }
        crossing.go();
        // A window that nobody sees is not drawn, and it should not wait for that
        Task::perform(tokio::time::sleep(Duration::from_millis(200)), |()| {
            AppMessage::Ui(UiMessage::StageLeft)
        })
    }

    /// The window shows its other look from now on.
    fn leave_look(&mut self) -> Task<AppMessage> {
        if self.ui.stage.crossing.step != Step::Leaving {
            return Task::none();
        }
        self.ui.stage.crossing.arrive();
        // What someone wants to type in was not there until now
        self.field_behind_stage
            .take()
            .map_or_else(Task::none, |id| {
                let field = || widget::Id::new(id);
                Task::batch([operation::focus(field()), operation::select_all(field())])
            })
    }

    fn fill_screen(&mut self, full: bool) -> Task<AppMessage> {
        if self.ui.stage.full == full {
            return Task::none();
        }
        self.ui.stage.full = full;
        let mode = if full {
            window::Mode::Fullscreen
        } else {
            window::Mode::Windowed
        };
        self.main_window
            .map_or_else(Task::none, |window| window::set_mode(window, mode))
    }

    fn handle_animation_tick(&mut self, now: Instant) -> Task<AppMessage> {
        let dt = self
            .last_anim_instant
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32().min(0.1))
            .unwrap_or(1.0 / 60.0);

        self.ui.anim_time += dt;
        if self.ui.anim_time > 100_000.0 {
            self.ui.anim_time -= 100_000.0;
        }

        let step = dt / miniplayer::COMES_UP_SECS;
        let shown = &mut self.ui.miniplayer_shown;
        *shown = if self.ui.miniplayer_hovered {
            (*shown + step).min(1.0)
        } else {
            (*shown - step).max(0.0)
        };

        if self.ui.stage.glow_blend < 1.0 {
            self.ui.stage.glow_blend =
                (self.ui.stage.glow_blend + dt / GLOW_CROSSFADE_SECS).min(1.0);
        }

        if self.ui.room_ambient_blend < 1.0 {
            self.ui.room_ambient_blend = (self.ui.room_ambient_blend + dt / 0.85_f32).min(1.0);
            if self.ui.room_ambient_blend >= 1.0 {
                self.ui.prev_room_ambient_url = None;
            }
        }

        self.step_tints(dt);
        if self.ui.page_loading {
            self.ui.page_waited += dt;
        }

        if self.ui.stage.open {
            // A record takes a moment to get going and to stop
            let wanted = if self.ui.is_playing() { 1.0 } else { 0.0 };
            let stage = &mut self.ui.stage;
            stage.record_speed += (wanted - stage.record_speed) * (1.0 - (-dt * 3.0).exp());
            stage.queue.step(dt);
            stage.record_angle = (stage.record_angle + RECORD_TURN * stage.record_speed * dt)
                % std::f32::consts::TAU;
        }

        if self.ui.stage.open && self.verify_dir.is_none() {
            let busy = !self.ui.is_playing()
                || self.ui.stage.queue.is_wanted()
                || (self.ui.stage.choosing && self.ui.stage_watching())
                || self.ui.card.is_some()
                || self.ui.menu.is_some()
                || self.ui.sound.open
                || self.ui.cast.open;
            if busy {
                self.stage_last_activity = now;
            }
            let idle = now.saturating_duration_since(self.stage_last_activity) > STAGE_IDLE_TIMEOUT;
            self.ui.stage.resting = idle;
            let step = dt / BARS_FADE_SECS;
            self.ui.stage.bars =
                (self.ui.stage.bars + if idle { -step } else { step }).clamp(0.0, 1.0);
        }

        // The first step after a pause is not a long one
        self.last_anim_instant = self.is_animating().then_some(now);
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
            let toast = self.ui.toasts.iter_mut().find(|toast| toast.id == id);
            match toast.filter(|toast| !toast.is_leaving) {
                // It fades until the next time
                Some(toast) => toast.is_leaving = true,
                None => self.remove_toast(id),
            }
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
                    self.ui.sound.sleep_left = self.sleep.minutes_left(now);
                }
                SleepTick::Remaining { fade_volume, .. } => {
                    self.ui.sound.sleep_left = self.sleep.minutes_left(now);
                    if let Some(vol) = fade_volume
                        && !self.ui.player.muted
                        && !self.ui.is_away()
                    {
                        self.ui.player.volume = vol;
                        self.services.audio.send(AudioCommand::SetVolume(vol));
                    }
                }
                SleepTick::Expired => {
                    self.ui.sound.sleep_left = None;
                    self.ui.sound.sleep_end_of_track = false;
                    let _ = self.pause();
                    if let Some(saved) = self.sleep.take_saved_volume()
                        && !self.ui.player.muted
                        && !self.ui.is_away()
                    {
                        self.ui.player.volume = saved;
                        self.services.audio.send(AudioCommand::SetVolume(saved));
                    }
                    return self.push_integration_snapshot();
                }
            }
        }

        Task::none()
    }

    // -----------------------------------------------------------------------
    // Navigation, Page Fetching & Image Queueing
    // -----------------------------------------------------------------------

    fn load_more_current_page(&mut self) -> Task<AppMessage> {
        if self.ui.collection.loading_more {
            return Task::none();
        }
        let Some((section, token)) = self.ui.current_page.as_ref().and_then(Page::more) else {
            return Task::none();
        };
        self.ui.collection.loading_more = true;
        let generation = self.page_gen;
        let client = self.services.client.clone();
        let route = self.ui.route.clone();
        Task::perform(
            services::fetch_continuation_page(client, route, token),
            move |result| AppMessage::MoreLoaded {
                generation,
                section,
                result,
            },
        )
    }

    /// Sorting and filtering only make sense for the whole list.
    fn load_the_rest(&mut self) -> Task<AppMessage> {
        let view = &self.ui.collection;
        if view.filter.trim().is_empty() && view.sort == TrackSort::Default {
            return Task::none();
        }
        self.load_more_current_page()
    }

    fn handle_more_loaded(
        &mut self,
        generation: u64,
        section: Option<usize>,
        result: Result<Page, String>,
    ) -> Task<AppMessage> {
        if generation != self.page_gen {
            return Task::none();
        }
        self.ui.collection.loading_more = false;
        match result {
            Ok(more) => {
                if let Some(page) = self.ui.current_page.as_mut() {
                    page.add(section, more);
                }
                self.load_the_rest()
            }
            Err(err) => {
                self.push_error_toast(format!("Could not load more. {err}"));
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

    fn enqueue_pin_images(&mut self, tasks: &mut Vec<Task<AppMessage>>) {
        let urls: Vec<String> = self
            .ui
            .pins
            .iter()
            .filter_map(|p| p.thumb.clone())
            .collect();
        for url in urls {
            self.enqueue_image_fetch(url, tasks);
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

    /// `anew` for when a copy from the last minutes would not do.
    fn fetch_sidebar_library_tab(
        &mut self,
        tab: SidebarLibraryTab,
        anew: bool,
    ) -> Task<AppMessage> {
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
        self.of_account(Task::perform(
            services::fetch_library(client, storage, lib_tab, anew),
            move |result| AppMessage::SidebarLibraryLoaded { tab, result },
        ))
    }

    fn fetch_all_sidebar_library(&mut self) -> Task<AppMessage> {
        if !self.ui.account.signed_in || self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        Task::batch([
            self.fetch_sidebar_library_tab(SidebarLibraryTab::Playlists, false),
            self.fetch_sidebar_library_tab(SidebarLibraryTab::Albums, false),
            self.fetch_sidebar_library_tab(SidebarLibraryTab::Artists, false),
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
                    self.enqueue_image_fetch(url.to_owned(), tasks);
                }
                items.push(item.clone());
            }
        }
        match tab {
            SidebarLibraryTab::Playlists => {
                let about = |item: &Item| {
                    let id = normalize_playlist_id(&item.browse.as_ref()?.id).to_owned();
                    Some((id, item.title.clone()))
                };
                let playlists = items.iter().filter_map(about).collect();
                self.services.integrations.set_playlists(playlists);
                self.ui.sidebar_library.playlists = items;
            }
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

    fn play_downloaded_track(
        &mut self,
        video_id: &str,
        collection_id: Option<&str>,
    ) -> Task<AppMessage> {
        let qitems = self.queue_of_downloads(&listed_songs(&self.ui, collection_id), collection_id);
        if let Some(idx) = qitems.iter().position(|q| q.track.id == video_id) {
            return self.play_downloads(qitems, idx, false, collection_id);
        }

        if let Some(dl) = self.ui.downloads.tracks.get(video_id).cloned() {
            let track = self.track_from_downloaded(&dl, collection_id);
            let only = vec![QueueItem {
                track,
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }];
            return self.play_downloads(only, 0, false, collection_id);
        }

        Task::none()
    }

    fn play_downloaded_collection(
        &mut self,
        collection_id: Option<&str>,
        shuffle: bool,
    ) -> Task<AppMessage> {
        let kept = collection_id.and_then(|id| self.ui.downloads.collections.get(id));
        // All of an album, but of everything only what is looked for, as in Electron
        let songs = match kept {
            Some(kept) => kept_songs(&self.ui, Some(kept)),
            None => listed_songs(&self.ui, None),
        };
        let qitems = self.queue_of_downloads(&songs, collection_id);
        self.play_downloads(qitems, 0, shuffle, collection_id)
    }

    fn queue_of_downloads(
        &self,
        songs: &[&DownloadedTrack],
        collection_id: Option<&str>,
    ) -> Vec<QueueItem> {
        let queued = songs.iter().map(|song| QueueItem {
            track: self.track_from_downloaded(song, collection_id),
            set_video_id: None,
            counterpart_id: None,
            is_automix: false,
        });
        queued.collect()
    }

    fn start_playback(
        &mut self,
        mut track: Track,
        queue_items: Option<Vec<QueueItem>>,
        current_idx: Option<usize>,
        playlist_id: Option<String>,
        autoplay: bool,
        upcoming: Upcoming,
    ) -> Task<AppMessage> {
        self.end_play();
        self.playback_gen = self.new_number();
        let generation = self.playback_gen;

        if let Some(items) = queue_items {
            self.growth = Growth::of(self.growth.queue + 1);
            self.queue
                .set_queue(items, current_idx, playlist_id.clone());
        } else if let Some(idx) = current_idx {
            self.queue.current_index = Some(idx);
        }

        // Stop the currently playing track immediately so the previous song never keeps
        // playing while the newly clicked track resolves its stream.
        self.services.audio.send(AudioCommand::Stop);

        self.pending_stream_autoplay = autoplay;
        self.sound_found = false;
        self.ui.player.state = if autoplay {
            PlaybackState::Loading
        } else {
            PlaybackState::Paused
        };
        self.enrich_track_local(&mut track);
        self.ui.player.is_local = track.local_path.is_some()
            && (self.ui.config.downloads.offline_mode
                || self.ui.config.downloads.prefer_downloaded);
        let mut tasks = vec![self.show_song(track.clone(), playlist_id.clone())];

        // 1. Where to stream it from
        tasks.push(self.find_sound());

        // 2. What comes next, and where its lyrics and what is related to it are
        match upcoming {
            Upcoming::Ask(params) if !self.ui.config.downloads.offline_mode => {
                self.growth.asked = true;
                let client = self.services.client.clone();
                let video_id = Some(track.id);
                tasks.push(Task::perform(
                    services::fetch_queue_for_watch(client, video_id, playlist_id, params),
                    move |parsed| AppMessage::QueueLoaded {
                        generation,
                        parsed: parsed.unwrap_or_default(),
                    },
                ));
            }
            _ => tasks.extend([self.grow_queue(), self.want_related()]),
        }

        tasks.push(self.push_integration_snapshot());
        batch_tasks(tasks)
    }

    /// No two songs that are played have the same number, nor do those that only might be.
    fn new_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Writes down the play of the last song, and starts to count anew.
    fn end_play(&mut self) {
        self.flush_pending_play_record();
        self.accumulated_play_secs = 0.0;
        self.kept_play = None;
        self.kept_place = None;
        self.last_play_tick = None;
    }

    /// Puts a song in the place of the last one everywhere, wherever its sound comes from.
    fn show_song(&mut self, track: Track, playlist_id: Option<String>) -> Task<AppMessage> {
        self.settler
            .expect_track(track.id.clone(), playlist_id.clone());
        if let Some(cur) = self.queue.current_mut() {
            cur.track = track.clone();
        }

        self.next_up = None;
        self.pending_stream_start_secs = 0.0;
        self.pending_playlist_start = None;
        self.current_lyrics_browse_id = None;
        self.current_related_browse_id = None;
        self.growth.wants_next = false;
        self.growth.asked = false;
        self.sound_repairs = 0;
        self.video_headers.clear();
        self.video_asked_for = None;
        self.video_repairs = 0;
        self.video_ceiling = None;

        self.ab_loop.clear();
        self.sync_ab_loop();

        self.ui.scrub_preview_secs = None;
        self.ui.video = None;
        self.ui.related_loading = false;
        let appearance = &self.ui.config.appearance;
        if !appearance.panel_open || appearance.panel_tab != PanelTab::Related {
            self.ui.related_page = None;
            self.related_of = None;
        }

        self.ui.player.track = Some(track.clone());
        self.ui.player.playlist_id = playlist_id.or_else(|| self.queue.playlist_id.clone());
        self.ui.player.duration_secs = f64::from(track.duration_seconds);
        self.skips = Skips::default();
        let marks = self.want_marks();
        self.ui.player.position_secs = self.skips.music_start();
        self.ui.player.stream_codec = None;
        self.ui.player.stream_bitrate_kbps = None;
        self.ui.player.stream_video_quality = None;
        self.ui.player.video_sizes.clear();
        self.sync_queue_to_ui();

        self.ui.config.window.last_video_id = Some(track.id.clone());
        self.ui.config.window.last_playlist_id = self.ui.player.playlist_id.clone();
        self.config_dirty = true;

        let before = self.ui.lyrics.preview(self.ui.effective_position());
        self.ui.lyrics = ytmusic_ui::LyricsState {
            video_id: Some(track.id.clone()),
            loading: true,
            before,
            ..ytmusic_ui::LyricsState::default()
        };

        self.sync_audio_spectrum_and_video();

        let mut tasks = Vec::new();
        self.enqueue_track_cover_and_queue_images(&mut tasks);

        // What to leave out of it
        tasks.push(marks);

        // Fetch timed / plain / studio-borrowed lyrics
        let client_l = self.services.client.clone();
        let storage_l = self.services.storage.clone();
        let vid_l = track.id.clone();
        let segs_l = self.counterpart_segments.clone();
        tasks.push(Task::perform(
            services::fetch_lyrics_pipeline(client_l, storage_l, track, None, segs_l),
            move |(lyrics, offset_secs)| AppMessage::LyricsLoaded {
                video_id: vid_l,
                lyrics,
                offset_secs,
            },
        ));
        batch_tasks(tasks)
    }

    /// Those of the next songs and the last one, which are then there as soon as the song is.
    fn find_lyrics_ahead(&mut self) -> Task<AppMessage> {
        const NEXT: usize = 4;
        let now = self.queue.current_index.unwrap_or(0);
        let songs = self.queue.items.iter().skip(now + 1).take(NEXT);
        let before = now
            .checked_sub(1)
            .and_then(|last| self.queue.items.get(last));
        let songs: Vec<Track> = songs
            .chain(before)
            .map(|item| item.track.clone())
            .filter(|track| self.lyrics_ahead.insert(track.id.clone()))
            .collect();
        if songs.is_empty() || self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let is_skipping = self.ui.config.playback.skip_non_music;
        Task::future(async move {
            for song in songs {
                let (client, storage) = (client.clone(), storage.clone());
                // Where the words are kept already, nothing else would ask for these
                if is_skipping && can_skip_in(&song) && !client.is_offline() {
                    let http = client.http_client().clone();
                    let _ = services::find_marks(http, song.id.clone()).await;
                }
                services::fetch_lyrics_pipeline(client, storage, song, None, HashMap::new()).await;
            }
        })
        .discard()
    }

    /// Whether what is not music is left out of a song.
    fn skips_in(&self, track: &Track) -> bool {
        self.ui.config.playback.skip_non_music
            && !self.ui.config.downloads.offline_mode
            && can_skip_in(track)
    }

    /// Finds out what to leave out of the song, if anything is to be.
    fn want_marks(&mut self) -> Task<AppMessage> {
        self.take_marks(Vec::new());
        let track = self.ui.player.track.as_ref();
        let Some(track) = track.filter(|track| self.skips_in(track)) else {
            return Task::none();
        };
        let video_id = track.id.clone();
        if let Some(marks) = services::known_marks(&video_id) {
            self.take_marks(marks);
            return Task::none();
        }
        let generation = self.playback_gen;
        let http = self.services.client.http_client().clone();
        Task::perform(services::find_marks(http, video_id), move |marks| {
            AppMessage::MarksFound { generation, marks }
        })
    }

    /// Where a song that has yet to play begins with its music, as far as that is known.
    fn music_start_of(&self, track: &Track) -> f64 {
        let marks = self
            .skips_in(track)
            .then(|| services::known_marks(&track.id));
        let mut skips = Skips::default();
        let length = f64::from(track.duration_seconds);
        skips.set_marks(marks.flatten().unwrap_or_default(), length);
        skips.music_start()
    }

    fn take_marks(&mut self, marks: Vec<Mark>) {
        self.skips.set_marks(marks, self.ui.player.duration_secs);
        self.ui.player.left_out = self.skips.parts().to_vec();
    }

    /// The length of a song may only be known once it is looked up, or plays.
    fn fit_skips(&mut self) {
        if self.skips.fit(self.ui.player.duration_secs) {
            self.ui.player.left_out = self.skips.parts().to_vec();
        }
    }

    fn stream_finder(&self) -> services::StreamFinder {
        let mut config = self.ui.config.clone();
        // Another device cannot reach the files here
        config.downloads.prefer_downloaded &= !self.ui.is_away();
        services::StreamFinder {
            client: self.services.client.clone(),
            cache: self.services.stream_cache.clone(),
            downloads: self.services.downloads.clone(),
            bin_dir: self.services.paths.bin_dir(),
            temp_dir: self.services.paths.cache_dir.clone(),
            config,
        }
    }

    /// Plays a music video where it is seen.
    fn watch_video(
        &mut self,
        item: Item,
        context_items: Arc<[Item]>,
        playlist_id: Option<String>,
        large: bool,
    ) -> Task<AppMessage> {
        let id = QueueManager::track_from_item(&item).map(|track| track.id);
        let is_current =
            |app: &Self| app.ui.player.track.as_ref().map(|track| &track.id) == id.as_ref();

        self.ui.config.playback.show_video_by_default = true;
        self.ui.stage.reading = false;
        let mut tasks = Vec::new();
        if !large {
            tasks.push(self.handle_ui(UiMessage::SelectPanelTab(PanelTab::Playing)));
        }
        if !is_current(self) {
            tasks.push(self.play_catalog_item(item, context_items, playlist_id));
        } else if !self.ui.is_playing() && self.ui.player.state != PlaybackState::Loading {
            tasks.push(self.toggle_play_pause());
        }
        if large && is_current(self) {
            tasks.push(self.open_stage());
        }
        self.persist_config();
        self.sync_audio_spectrum_and_video();
        tasks.push(self.fetch_video_if_missing());
        batch_tasks(tasks)
    }

    /// The video of the song in the size that was chosen, where it is known.
    fn video_source(&mut self) -> Option<VideoSource> {
        let player = &mut self.ui.player;
        let lines = self.ui.viewport_h.max(1.0).ceil() as u32;
        let size = self
            .ui
            .config
            .quality
            .video
            .pick(&player.video_sizes, lines)?;
        // One that comes too slowly is of no use
        let sizes = &player.video_sizes;
        let size = self
            .video_ceiling
            .and_then(|ceiling| sizes.iter().find(|size| size.lines < ceiling))
            .filter(|below| below.lines < size.lines)
            .unwrap_or(size);
        let quick = if size.lines > 1080 {
            VideoQuality::P720
        } else {
            VideoQuality::P480
        };
        let quick = quick
            .pick(sizes, 0)
            .filter(|quick| size.lines > 720 && quick.lines < size.lines);
        player.stream_video_quality = Some(size.label.clone());
        Some(VideoSource {
            url: size.url.clone(),
            headers: self.video_headers.clone(),
            tall: size.lines > 1080,
            quick: quick.map(|quick| quick.url.clone()),
        })
    }

    fn send_video(&self, video: Option<VideoSource>) {
        self.services.audio.send(AudioCommand::SetVideo {
            generation: self.playback_gen,
            video,
        });
    }

    /// Asks for the video of a song that plays from its file, once its sound is there.
    fn fetch_video_if_missing(&mut self) -> Task<AppMessage> {
        let missing = self.ui.shows_video()
            && self.ui.player.video_sizes.is_empty()
            && self.sound_found
            && !self.ui.config.downloads.offline_mode;
        let id = self.ui.player.track.as_ref().map(|track| track.id.clone());
        if !missing || self.video_asked_for == id {
            return Task::none();
        }
        self.video_asked_for = id;
        self.fetch_video(false)
    }

    fn fetch_video(&self, again: bool) -> Task<AppMessage> {
        let Some(id) = self.ui.player.track.as_ref().map(|track| track.id.clone()) else {
            return Task::none();
        };
        let finder = self.stream_finder();
        let generation = self.playback_gen;
        Task::perform(
            async move {
                if again {
                    finder.stream_again(&id).await
                } else {
                    finder.stream(&id).await
                }
            },
            move |result| AppMessage::VideoFound { generation, result },
        )
    }

    fn handle_video_found(&mut self, generation: u64, result: Result<ResolvedStream, String>) {
        if generation != self.playback_gen {
            return;
        }
        match result {
            Ok(stream) if !stream.video_sizes.is_empty() => {
                self.ui.player.video_sizes = stream.video_sizes;
                self.video_headers = stream.headers;
                let video = self.video_source();
                self.send_video(video);
            }
            Ok(_) => tracing::warn!("there is no video in what was found"),
            Err(error) => self.push_error_toast(format!("Couldn't show the video: {error}")),
        }
    }

    fn handle_video_lost(&mut self, trouble: VideoTrouble) -> Task<AppMessage> {
        const REPAIRS: u32 = 3;
        /// One that breaks this long after the last time was fine in between.
        const FINE: Duration = Duration::from_secs(120);
        let reason = match trouble {
            VideoTrouble::NoFfmpeg => {
                self.push_error_toast("Music videos need ffmpeg, which is not installed.");
                return Task::none();
            }
            VideoTrouble::TooSlow => {
                let shown = self.ui.player.stream_video_quality.as_deref();
                let mut sizes = self.ui.player.video_sizes.iter();
                let lines = sizes
                    .find(|size| shown == Some(size.label.as_str()))
                    .map(|size| size.lines);
                tracing::warn!("the video comes too slowly at {lines:?} lines");
                if lines.is_some_and(|lines| lines > 480) {
                    self.video_ceiling = lines;
                    let video = self.video_source();
                    self.send_video(video);
                }
                return Task::none();
            }
            VideoTrouble::Stream(reason) => reason,
        };
        tracing::warn!("the video broke: {reason}");
        if self.video_broke.is_none_or(|at| at.elapsed() > FINE) {
            self.video_repairs = 0;
        }
        self.video_broke = Some(Instant::now());
        if self.video_repairs >= REPAIRS {
            self.push_error_toast("The video stopped. The song plays on without it.");
            return Task::none();
        }
        self.video_repairs += 1;
        self.fetch_video(true)
    }

    fn handle_stream_resolved(
        &mut self,
        generation: u64,
        video_id: String,
        result: Result<(AudioSource, Option<ResolvedStream>), String>,
    ) -> Task<AppMessage> {
        if generation != self.playback_gen {
            return Task::none();
        }
        match result {
            Ok(found) if self.ui.is_away() && self.waits_for_name() => {
                Task::perform(tokio::time::sleep(Duration::from_millis(200)), move |()| {
                    AppMessage::StreamResolved {
                        generation,
                        video_id: video_id.clone(),
                        result: Ok(found.clone()),
                    }
                })
            }
            Ok((_, resolved)) if self.ui.is_away() => self.load_there(&video_id, resolved),
            Ok((source, resolved_opt)) => {
                self.show_source(&video_id, source.is_local(), resolved_opt);
                // The player forgets it with each song that it loads
                self.next_up = None;
                self.sound_opened = false;

                self.fit_skips();
                let start_secs = std::mem::take(&mut self.pending_stream_start_secs);
                let start_secs = self.skips.start_at(start_secs);
                self.ui.player.position_secs = start_secs;

                let video = self.video_source();
                self.ended_early = false;
                self.services.audio.send(AudioCommand::Load {
                    generation,
                    source,
                    video,
                    autoplay: self.pending_stream_autoplay,
                    start_secs,
                });
                self.sync_audio_spectrum_and_video();
                Task::batch([
                    self.fetch_video_if_missing(),
                    self.push_integration_snapshot(),
                ])
            }
            Err(reason) => self.sound_trouble(reason),
        }
    }

    /// Notes where the sound of the song comes from, now that it is known.
    fn show_source(&mut self, video_id: &str, is_local: bool, resolved: Option<ResolvedStream>) {
        self.sound_found = true;
        self.looking_up = false;
        self.ui.player.is_local = is_local;
        if let Some(resolved) = resolved {
            self.ui.player.stream_codec = Some(resolved.codec);
            self.ui.player.stream_bitrate_kbps = resolved.bitrate_kbps;
            self.ui.player.video_sizes = resolved.video_sizes;
            self.video_headers = resolved.headers;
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
        } else if let Some(dl) = self.ui.downloads.tracks.get(video_id) {
            self.ui.player.stream_codec = Some(dl.format.clone());
            self.ui.player.stream_bitrate_kbps = dl.bitrate_kbps;
        }
    }

    fn handle_queue_loaded(&mut self, generation: u64, parsed: ParsedQueue) -> Task<AppMessage> {
        if generation != self.playback_gen {
            return Task::none();
        }

        self.growth.asked = false;
        let starting_playlist = self.pending_playlist_start.take();

        self.counterpart_segments
            .extend(parsed.counterpart_segments);
        if parsed.lyrics_browse_id.is_some() {
            self.current_lyrics_browse_id = parsed.lyrics_browse_id.clone();
        }
        if parsed.related_browse_id.is_some() {
            self.current_related_browse_id = parsed.related_browse_id.clone();
        }
        self.ui.related_loading = false;

        let mut tasks = Vec::new();

        if parsed.items.is_empty() {
            if starting_playlist.is_some() {
                self.ui.player.state = PlaybackState::Stopped;
                self.push_error_toast("Could not load the tracks of this playlist");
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
                let playing = self.start_playback(
                    first_track,
                    Some(items),
                    Some(idx),
                    pid,
                    self.pending_stream_autoplay,
                    Upcoming::Known,
                );
                if parsed.continuation.is_some() {
                    self.growth.token = parsed.continuation;
                }
                return playing;
            }

            // Case B: enrich single-track or placeholder metadata with watch-next items
            let current_vid = self.ui.player.track.as_ref().map(|t| t.id.clone());
            if let Some(ref vid) = current_vid
                && let Some(rich) = parsed.items.iter().find(|q| q.track.id == *vid)
                && let Some(cur) = self.ui.player.track.as_mut()
            {
                if cur.title == UNNAMED || cur.title.is_empty() {
                    cur.title = rich.track.title.clone();
                }
                // A link or a list may not have told whether it is a video
                if rich.track.video_type != VideoType::Unknown {
                    cur.video_type = rich.track.video_type;
                    if let Some(queued) = self.queue.current_mut()
                        && queued.track.id == *vid
                    {
                        queued.track.video_type = rich.track.video_type;
                    }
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
                self.growth.token = parsed.continuation.clone();
                if let Some(cur_track) = self.ui.player.track.clone()
                    && let Some(cur_q) = self.queue.current_mut()
                {
                    cur_q.track = cur_track;
                }
                self.sync_queue_to_ui();
            }

            self.sync_audio_spectrum_and_video();
            tasks.push(self.fetch_video_if_missing());
            self.enqueue_track_cover_and_queue_images(&mut tasks);
            tasks.push(self.push_integration_snapshot());
        }

        // Re-attempt lyrics when watch-next delivers a newly discovered lyrics_browse_id OR
        // official YouTube counterpart segmentMap that can upgrade plain/unsure MV lyrics.
        let needs_lyrics_upgrade = self.ui.player.track.as_ref().is_some_and(|t| {
            let has_counterpart = self.counterpart_segments.contains_key(&t.id);
            match self.ui.lyrics.lyrics.as_ref() {
                None => self.current_lyrics_browse_id.is_some() || has_counterpart,
                Some(l) => has_counterpart && l.unsure,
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

        tasks.push(self.want_related());
        tasks.push(self.grow_queue());
        tasks.push(self.go_on_if_waiting());
        batch_tasks(tasks)
    }

    fn handle_audio_event(&mut self, ev: AudioEvent) -> Task<AppMessage> {
        if self.ended_early {
            return Task::none();
        }
        match ev {
            AudioEvent::StateChanged { generation, state } => {
                if generation != self.playback_gen || !self.sound_found {
                    return Task::none();
                }
                if matches!(state, PlaybackState::Playing | PlaybackState::Paused) {
                    self.sound_opened = true;
                }
                let state = match state {
                    PlaybackState::Loading if !self.pending_stream_autoplay => {
                        PlaybackState::Paused
                    }
                    state => state,
                };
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
                seeks,
                position_secs,
                duration_secs,
                is_live,
            } => {
                let is_late = seeks < self.services.audio.seeks();
                if generation != self.playback_gen || is_late {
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
                self.keep_place(PLACE_STEP_SECS);
                self.fit_skips();

                let now = Instant::now();
                if self.ui.player.state == PlaybackState::Playing {
                    if let Some(prev) = self.last_play_tick {
                        let dt = now.saturating_duration_since(prev).as_secs_f64().min(2.0);
                        self.accumulated_play_secs += dt;
                    }
                    self.last_play_tick = Some(now);
                    self.keep_play(PLAY_RECORD_STEP_SECS);
                    self.tell_youtube(false);
                    if self.accumulated_play_secs > 10.0 {
                        self.unplayable = 0;
                    }
                }

                if let Some(loop_start) = self.ab_loop.should_loop(position_secs, now) {
                    self.send_seek(loop_start);
                    self.ui.player.position_secs = loop_start;
                }
                let has_skipped = match self.skip_at(position_secs) {
                    Some(Skip::SongOver) => return self.end_early(),
                    Some(Skip::To(music)) => {
                        self.send_seek(music);
                        self.ui.player.position_secs = music;
                        true
                    }
                    None => false,
                };

                self.light_lyric_at(self.ui.effective_position());
                services::keep_quiet(services::Quiet {
                    generation,
                    from: position_secs,
                    until: self.next_change_after(position_secs),
                });

                let mut tasks = vec![self.prepare_next()];

                // Throttled live snapshot push to OS integrations
                let should_push = self.last_integration_push.is_none_or(|prev| {
                    now.saturating_duration_since(prev) >= INTEGRATION_PROGRESS_THROTTLE
                });
                if should_push || has_skipped {
                    tasks.push(self.push_integration_snapshot());
                }

                batch_tasks(tasks)
            }

            AudioEvent::NextBegan { generation, next } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.next_began(next)
            }

            AudioEvent::TrackEnded { generation, .. } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.song_ended()
            }

            AudioEvent::Spectrum(frame) => {
                if self.verify_dir.is_none() {
                    self.ui.spectrum = frame;
                }
                Task::none()
            }

            AudioEvent::VideoReady { generation } => {
                if generation == self.playback_gen {
                    self.ui.video = Some(self.services.audio.screen());
                }
                Task::none()
            }

            AudioEvent::VideoLost {
                generation,
                trouble,
            } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.handle_video_lost(trouble)
            }

            AudioEvent::Error {
                generation,
                message,
            } => {
                if generation != self.playback_gen {
                    return Task::none();
                }
                self.sound_trouble(message)
            }
        }
    }

    /// Ends the song where nothing but credits are left.
    fn end_early(&mut self) -> Task<AppMessage> {
        self.ended_early = true;
        self.services.audio.send(AudioCommand::Stop);
        let what_now = self.song_ended();
        if self.ui.player.state == PlaybackState::Paused {
            // It would go on in the credits, and starts over instead
            self.ui.player.state = PlaybackState::Stopped;
            self.ui.player.position_secs = self.skips.music_start();
            self.keep_place(0.0);
            return Task::batch([what_now, self.push_integration_snapshot()]);
        }
        what_now
    }

    /// Whether to go on elsewhere than at `position_secs`, which is where the song plays now.
    fn skip_at(&mut self, position_secs: f64) -> Option<Skip> {
        if self.ab_loop.is_active() {
            self.skips.choose(position_secs);
            return None;
        }
        let is_dragging = self.ui.scrub_preview_secs.is_some();
        if self.ui.player.state != PlaybackState::Playing || is_dragging {
            return None;
        }
        self.skips.skip_at(position_secs)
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
        self.skips.choose(target);
        self.ui.player.position_secs = target;
        if self.sound_found {
            self.send_seek(target);
        } else {
            self.pending_stream_start_secs = target;
        }
        self.keep_place(PLACE_STEP_SECS);
        self.light_lyric_at(target);
        self.push_integration_snapshot()
    }

    fn send_seek(&self, secs: f64) {
        self.services.audio.send(AudioCommand::Seek {
            generation: self.playback_gen,
            secs,
        });
    }

    /// A song that has just been started begins there. The slider needs its length, which may not be known yet.
    fn go_on_at(&mut self, secs: f64, duration_secs: f64) -> Task<AppMessage> {
        if secs <= 0.0 {
            return Task::none();
        }
        if self.ui.player.duration_secs <= 0.0 {
            self.ui.player.duration_secs = duration_secs;
        }
        self.seek_to(secs)
    }

    /// Writes down where the song is, once that is `step` seconds away from what was written last. Without its
    /// length it could not go on there.
    fn keep_place(&mut self, step: f64) {
        let player = &self.ui.player;
        let Some(track) = player.track.as_ref() else {
            return;
        };
        let position_secs = if track.is_live {
            0.0
        } else {
            player.position_secs
        };
        let duration_secs = player.duration_secs;
        let is_kept = self.kept_place.is_some_and(|(place, duration)| {
            (position_secs - place).abs() < step && duration == duration_secs
        });
        if self.verify_dir.is_some() || is_kept {
            return;
        }
        let place = Place {
            video_id: track.id.clone(),
            position_secs,
            duration_secs,
        };
        self.kept_place = Some((position_secs, duration_secs));
        if let Err(error) = self.services.storage.keep_place(&place) {
            tracing::warn!("The place in the song could not be kept: {error}");
        }
    }

    /// Until when the position does not matter: the seek bar moves by less than a pixel, the time shows the
    /// same second and no other line is sung.
    fn next_change_after(&self, position_secs: f64) -> f64 {
        let step = (self.ui.player.duration_secs / SEEK_BAR_STEPS).clamp(0.0, 0.25);
        let line = self.ui.lyrics.next_line_at(position_secs);
        let loop_end = self.ab_loop.bounds().map(|(_, end)| end);
        let skip = self.skips.next_part_after(position_secs);
        [line, loop_end, skip]
            .into_iter()
            .flatten()
            .filter(|at| *at > position_secs)
            .fold(position_secs + step, f64::min)
            .min(position_secs.floor() + 1.0)
    }

    fn light_lyric_at(&mut self, position_secs: f64) {
        self.ui.lyrics.active_line = self.ui.lyrics.line_at(position_secs);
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
        self.keep_play(1.0);
        self.tell_youtube(true);
    }

    /// Has YouTube know about the play once it counts here.
    fn tell_youtube(&self, is_over: bool) {
        if let Some(((play, _), track)) = self.kept_play.zip(self.ui.player.track.as_ref()) {
            let secs = self.accumulated_play_secs;
            self.services.plays.heard(play, &track.id, secs, is_over);
        }
    }

    /// Writes the play to the history once it counts, and how long it was heard every `step` seconds.
    fn keep_play(&mut self, step: f64) {
        let heard = self.accumulated_play_secs;
        if heard < PLAY_RECORD_THRESHOLD_SECS || self.verify_dir.is_some() {
            return;
        }
        let storage = &self.services.storage;
        if let Some((row, kept)) = self.kept_play {
            if heard - kept >= step {
                self.kept_play = Some((row, heard));
                if let Err(error) = storage.lengthen_play(row, heard.round() as u32) {
                    tracing::warn!("The play could not be kept: {error}");
                }
            }
            return;
        }
        let Some(track) = self.ui.player.track.as_ref() else {
            return;
        };
        let record = PlayRecord {
            at_ms: chrono::Utc::now().timestamp_millis() - (heard * 1000.0) as i64,
            video_id: track.id.clone(),
            title: track.title.clone(),
            artists: track.artists.clone(),
            album: track.album.clone(),
            thumb: best_thumbnail(&track.thumbnails, 240)
                .map(str::to_owned)
                .or_else(|| track.local_cover_path.clone()),
            seconds: heard.round() as u32,
            is_podcast: is_podcast_track(track),
            playlist_id: track
                .playlist_id
                .clone()
                .or_else(|| self.queue.playlist_id.clone()),
            channel_id: track.channel_id.clone(),
        };
        match storage.record_play(&record) {
            Ok(row) => {
                self.kept_play = Some((row, heard));
                self.ui.lately = storage.lately().unwrap_or_default();
            }
            Err(error) => tracing::warn!("The play could not be kept: {error}"),
        }
    }

    /// Looks up what is related to the song if someone looks at that. Until it is there the last one's stays.
    fn want_related(&mut self) -> Task<AppMessage> {
        let appearance = &self.ui.config.appearance;
        let is_shown = appearance.panel_open && appearance.panel_tab == PanelTab::Related;
        let current = self.ui.player.track.as_ref().map(|track| &track.id);
        if !is_shown || self.related_of.as_ref() == current || self.ui.related_loading {
            return Task::none();
        }
        self.fetch_related_for_current()
    }

    fn fetch_related_for_current(&mut self) -> Task<AppMessage> {
        let Some(track) = self.ui.player.track.as_ref() else {
            return Task::none();
        };
        if self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        let Some(browse_id) = self.current_related_browse_id.clone() else {
            if self.growth.asked {
                // The queue that is on its way says it
                self.ui.related_loading = true;
                return Task::none();
            }
            self.ui.related_loading = true;
            let generation = self.playback_gen;
            let client = self.services.client.clone();
            return Task::perform(
                services::fetch_queue_for_watch(client, Some(track.id.clone()), None, None),
                move |parsed| AppMessage::TabsLoaded {
                    generation,
                    parsed: parsed.unwrap_or_default(),
                },
            );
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
                if self.ui.is_playing() {
                    return Task::none();
                }
                self.resume()
            }
            IntegrationEvent::Pause => {
                if !self.ui.is_playing() {
                    return Task::none();
                }
                self.pause()
            }
            IntegrationEvent::TogglePlayPause => self.toggle_play_pause(),
            IntegrationEvent::Stop => {
                self.flush_pending_play_record();
                self.playback_gen = self.new_number();
                self.next_up = None;
                self.looking_up = false;
                self.services.audio.send(AudioCommand::Stop);
                self.ui.player.state = PlaybackState::Stopped;
                self.ui.player.position_secs = 0.0;
                self.keep_place(0.0);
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
            IntegrationEvent::SetShuffle(on) if on != self.ui.player.shuffle => {
                self.handle_ui(UiMessage::ToggleShuffle)
            }
            IntegrationEvent::SetShuffle(_) => Task::none(),
            IntegrationEvent::SetLike(status) => {
                if let Some(vid) = self.ui.player.track.as_ref().map(|t| t.id.clone()) {
                    return self.rate_video(vid, status);
                }
                Task::none()
            }
            IntegrationEvent::ToggleLike => self.handle_ui(UiMessage::ToggleLikeCurrent),
            IntegrationEvent::ToggleDislike => self.handle_ui(UiMessage::ToggleDislikeCurrent),
            IntegrationEvent::PlayQueueIndex(idx) => self.handle_ui(UiMessage::PlayQueueIndex(idx)),
            IntegrationEvent::QueueRemove(at) => self.handle_ui(UiMessage::QueueRemoveIndex(at)),
            IntegrationEvent::QueueMove { from, to } => {
                self.handle_ui(UiMessage::QueueMoveItem { from, to })
            }
            IntegrationEvent::QueueAdd {
                video_id,
                playlist_id,
                index,
            } => {
                let client = self.services.client.clone();
                Task::perform(
                    services::fetch_queue_for_watch(client, video_id.clone(), playlist_id, None),
                    move |found| {
                        let mut items = found.unwrap_or_default().items;
                        // What follows a song is its radio
                        items.truncate(video_id.as_ref().map_or(usize::MAX, |_| 1));
                        AppMessage::QueuedByCompanion { index, items }
                    },
                )
            }
            IntegrationEvent::PlayVideo {
                video_id,
                playlist_id,
            } => self.play_watch_endpoint(
                WatchEndpoint {
                    video_id,
                    playlist_id,
                    params: None,
                    index: None,
                },
                true,
            ),
            IntegrationEvent::ShowMainWindow => self.show_main_window(),
            IntegrationEvent::ToggleMainWindow => match self.main_window {
                Some(id) => self.hide_main_window(id),
                None => self.show_main_window(),
            },
            IntegrationEvent::TrayChecked(problem) => {
                self.ui.integrations.tray_err = problem;
                self.wait_for_tray()
            }
            IntegrationEvent::QuitApp => self.begin_shutdown(),
            IntegrationEvent::CompanionAuthRequested { app_name, code } => {
                self.ui.modal = Some(ModalKind::CompanionPairing { app_name, code });
                self.show_main_window()
            }
            IntegrationEvent::CompanionAuthOver { code: over } => {
                if matches!(&self.ui.modal, Some(ModalKind::CompanionPairing { code, .. }) if *code == over)
                {
                    self.ui.modal = None;
                }
                Task::none()
            }
            IntegrationEvent::DiscordChanged(why) => {
                self.ui.integrations.discord_err = why;
                Task::none()
            }
            IntegrationEvent::CompanionsChanged(apps) => {
                let known = self.ui.integrations.companion_apps.len();
                self.ui.integrations.companion_apps = shown_companions(apps);
                if self.ui.integrations.companion_apps.len() > known {
                    // One at a time
                    return self.accept_companions(false);
                }
                Task::none()
            }
        }
    }

    /// Nobody has to remember to switch it off again.
    fn accept_companions(&mut self, on: bool) -> Task<AppMessage> {
        self.ui.integrations.accepts_companions = on;
        self.services.integrations.accept_companions(on);
        self.accepting_since += 1;
        if !on {
            return Task::none();
        }
        let since = self.accepting_since;
        Task::perform(tokio::time::sleep(ACCEPTS_FOR), move |()| {
            AppMessage::AcceptedLongEnough(since)
        })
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
        let mut now = self.ui.player.clone();
        // Nobody else has to hear of a song before its name is known
        now.track = now.track.filter(|track| track.title != UNNAMED);
        self.services.integrations.update_snapshot(now);
        Task::none()
    }

    fn sync_integration_health_from_lock(&mut self) {
        let h = self.services.integrations.health();
        self.ui.integrations.media_controls_err = h.media_controls;
        self.ui.integrations.tray_err = h.tray;
        self.ui.integrations.hotkeys_err = h.hotkeys;
        self.ui.integrations.lastfm_err = h.lastfm;
        self.ui.integrations.companion_err = h.companion;
        let apps = self.services.integrations.authorized_companion_apps();
        self.ui.integrations.companion_apps = shown_companions(apps);
    }

    // -----------------------------------------------------------------------
    // Helper Actions (Mutations, Auth, Lyrics, Sound, Downloads, Modals)
    // -----------------------------------------------------------------------

    fn toggle_miniplayer(&mut self) -> Task<AppMessage> {
        if !self.leaving.is_empty() {
            // The second click of two, in the window that is about to close
            return Task::none();
        }
        if self.ui.miniplayer_open {
            return self.show_main_window();
        }
        let smallest = miniplayer::SMALLEST;
        let w = self.ui.config.window.mini_width.max(smallest.width);
        let h = self.ui.config.window.mini_height.max(smallest.height);
        self.ui.miniplayer_size = (w, h);
        self.ui.miniplayer_hovered = false;
        self.ui.miniplayer_shown = 0.0;
        let level = if self.ui.config.window.mini_always_on_top {
            window::Level::AlwaysOnTop
        } else {
            window::Level::Normal
        };
        let kept = self.ui.config.window.mini_at;
        let kept = kept.map(|(x, y)| Point::new(x, y));
        // In the lower right corner of the window it stands in for
        let corner =
            Vector::new(self.ui.viewport_w, self.ui.viewport_h) - Vector::new(344.0, 344.0);
        let at = kept.or(self.main_at.map(|main| main + corner));
        let settings = window::Settings {
            size: Size::new(w, h),
            position: placed(at),
            min_size: Some(smallest),
            level,
            decorations: false,
            icon: create_app_icon(),
            platform_specific: platform_window_settings(),
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        let (id, open_task) = window::open(settings);
        self.mini_window = Some(id);
        self.mini_from_tray = self.main_window.is_none();
        self.keeps_place = false;
        self.ui.miniplayer_open = true;
        let main = self.main_window.filter(|_| self.verify_dir.is_none());
        if main.is_some() {
            self.persist_config();
            self.main_window = None;
        }
        self.sync_audio_spectrum_and_video();
        let latest = self.close_when_replaced(main, id);
        Task::batch([latest, open_task.map(AppMessage::WindowOpened)])
    }

    fn open_found(&mut self, item: Item) -> Task<AppMessage> {
        if item.kind.is_playable_track() && !item.unavailable {
            let play = UiMessage::PlayItem {
                context_items: [item.clone()].into(),
                playlist_id: item.playlist_id.clone(),
                item,
            };
            return self.handle_ui(play.watching(true));
        }
        if let Some(target) = item.browse {
            return self.navigate_to(Route::Browse { target }, true);
        }
        if let Some(ep) = item.play {
            return self.play_watch_endpoint(ep, true);
        }
        Task::none()
    }

    /// Takes the keyboard away from the search box.
    fn leave_search(&mut self) -> Task<AppMessage> {
        self.ui.search.focused = false;
        self.ui.search.chosen = None;
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    fn submit_search_query(&mut self, query: String) -> Task<AppMessage> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let _ = self.services.storage.record_search(&query, now_ms);
        self.ui.search.history = self
            .services
            .storage
            .list_search_history(20)
            .unwrap_or_default();
        let params = None;
        let open = self.navigate_to(Route::Search { query, params }, true);
        Task::batch([self.leave_search(), open])
    }

    fn rate_video(&mut self, video_id: String, next_status: LikeStatus) -> Task<AppMessage> {
        let wants = match next_status {
            LikeStatus::Dislike => "rate songs",
            _ => "like songs",
        };
        if !self.require_signed_in_toast(wants) {
            return Task::none();
        }
        let before = self.ui.like_overrides.insert(video_id.clone(), next_status);
        let current = self.ui.player.track.as_ref();
        let current = current.filter(|track| track.id == video_id);
        let before = before.or(current.map(|track| track.like_status));
        let was_liked = before.is_none_or(|before| before == LikeStatus::Like);
        self.pages.playlist_changed("LM");
        let tab = ytmusic_core::LibraryTab::Songs;
        self.pages.forget(&Route::Library { tab });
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
            LikeStatus::Like => "Added to liked music",
            LikeStatus::Dislike => "",
            LikeStatus::Indifferent | LikeStatus::Unknown if was_liked => {
                "Removed from liked music"
            }
            LikeStatus::Indifferent | LikeStatus::Unknown => "",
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
                        .map_err(|e| format!("Could not save the rating. {e}"))
                },
                |result| AppMessage::MutationFinished {
                    result,
                    refresh_page: false,
                },
            ),
        ])
    }

    fn toggle_save_current_collection(&mut self) -> Task<AppMessage> {
        if !self.require_signed_in_toast("save to your library") {
            return Task::none();
        }
        let page = self.ui.current_page.as_mut();
        let Some(header) = page.and_then(|page| page.header.as_mut()) else {
            return Task::none();
        };
        let Some(playlist_id) = header.playlist_id.clone() else {
            return Task::none();
        };
        let saved = !header.saved.unwrap_or(false);
        let is_album = header.kind == ItemKind::Album;
        header.saved = Some(saved);
        let client = self.services.client.clone();
        Task::perform(
            async move {
                let result = client.save_collection(&playlist_id, saved).await;
                (playlist_id, result.map_err(|error| error.to_string()))
            },
            move |(playlist_id, result)| AppMessage::CollectionSaved {
                playlist_id,
                saved,
                is_album,
                result,
            },
        )
    }

    fn toggle_subscribe_current_artist(&mut self) -> Task<AppMessage> {
        if !self.require_signed_in_toast("subscribe") {
            return Task::none();
        }
        let page = self.ui.current_page.as_mut();
        let Some(header) = page.and_then(|page| page.header.as_mut()) else {
            return Task::none();
        };
        let Some(ch) = header.channel.as_mut() else {
            return Task::none();
        };
        let next_sub = !ch.subscribed;
        ch.subscribed = next_sub;
        let channel_id = ch.id.clone();
        let title = &header.title;
        let client = self.services.client.clone();
        let msg = if next_sub {
            format!("Subscribed to {title}")
        } else {
            format!("Unsubscribed from {title}")
        };
        Task::perform(
            async move {
                client
                    .subscribe(&channel_id, next_sub)
                    .await
                    .map(|()| msg)
                    .map_err(|e| format!("Could not change the subscription. {e}"))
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
        let page = self.ui.current_page.as_ref();
        let Some(header) = page.and_then(|page| page.header.as_ref()) else {
            return Task::none();
        };
        let by = header.by.first().map(|by| by.text.clone());
        self.toggle_pin(PinnedItem {
            id: target.id.clone(),
            kind: header.kind,
            title: header.title.clone(),
            subtitle: header.subtitle.clone().or(by).unwrap_or_default(),
            thumb: best_thumbnail(&header.thumbs, 120).map(str::to_owned),
            browse: target,
            playlist_id: header.playlist_id.clone(),
        })
    }

    fn toggle_pin_item(&mut self, item: Item) -> Task<AppMessage> {
        let Some(browse) = item.browse else {
            return Task::none();
        };
        let by: Vec<&str> = item.artists.iter().map(|by| by.text.as_str()).collect();
        self.toggle_pin(PinnedItem {
            id: browse.id.clone(),
            kind: item.kind,
            subtitle: by.join(", "),
            title: item.title,
            thumb: best_thumbnail(&item.thumbs, 120).map(str::to_owned),
            browse,
            playlist_id: item.playlist_id,
        })
    }

    fn toggle_pin(&mut self, pin: PinnedItem) -> Task<AppMessage> {
        let storage = &self.services.storage;
        let title = &pin.title;
        let (kept, message) = if self.ui.is_pinned(&pin.id) {
            let kept = storage.remove_pin(&pin.id).map(|_| ());
            (kept, format!("Unpinned {title}"))
        } else {
            let kept = storage.add_pin(&pin);
            (kept, format!("Pinned {title} to sidebar"))
        };
        self.ui.pins = storage.list_pins().unwrap_or_default();
        match kept {
            Ok(()) => self.push_info_toast(message),
            Err(error) => {
                self.push_error_toast(format!("Could not change what is pinned. {error}"));
            }
        }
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
                let is_open = matches!(&self.ui.route, Route::Browse { target }
                    if normalize_playlist_id(&target.id) == normalize_playlist_id(&playlist_id));
                if is_open {
                    tasks.push(self.navigate_to(
                        Route::Library {
                            tab: ytmusic_core::LibraryTab::Playlists,
                        },
                        false,
                    ));
                }
                tasks.push(Task::perform(
                    async move {
                        let result = client
                            .delete_playlist(&playlist_id)
                            .await
                            .map(|()| format!("Deleted {title}"))
                            .map_err(|e| format!("Could not delete the playlist. {e}"));
                        (playlist_id, result)
                    },
                    |(playlist_id, result)| AppMessage::PlaylistDeleted {
                        playlist_id,
                        result,
                    },
                ));
                batch_tasks(tasks)
            }
            PendingConfirm::ClearDownloads => {
                self.growing_downloads.clear();
                let downloads = self.services.downloads.clone();
                let clear = async move { downloads.remove_everything().await };
                Task::perform(clear, |result| AppMessage::MutationFinished {
                    result: result
                        .map(|()| "Cleared all downloads".to_owned())
                        .map_err(|why| format!("Could not clear the downloads: {why}")),
                    refresh_page: false,
                })
            }
            PendingConfirm::RemoveDownloadedCollection {
                collection_id,
                title,
            } => {
                self.growing_downloads.remove(&collection_id);
                let dl = self.services.downloads.clone();
                let mut tasks = Vec::new();
                if matches!(
                    &self.ui.route,
                    Route::Downloads {
                        collection_id: Some(cur),
                    } if cur == &collection_id
                ) {
                    tasks.push(self.handle_ui(if self.ui.can_go_back {
                        UiMessage::GoBack
                    } else {
                        UiMessage::Navigate(Route::Downloads {
                            collection_id: None,
                        })
                    }));
                }
                tasks.push(Task::perform(
                    async move {
                        dl.remove_collection(&collection_id)
                            .await
                            .map(|()| format!("Removed {title} from downloads"))
                            .map_err(|e| format!("Could not remove the download. {e}"))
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
                privacy,
                video_ids,
                busy,
                error,
            } => {
                let clean_title = title.trim().to_owned();
                if clean_title.is_empty() {
                    *error = Some("Enter a playlist title.".to_owned());
                    return Task::none();
                }
                let desc = description.trim().to_owned();
                let (privacy, video_ids) = (privacy.status(), video_ids.clone());
                *busy = true;
                *error = None;
                let client = self.services.client.clone();
                Task::perform(
                    async move {
                        client
                            .create_playlist(&clean_title, &desc, privacy, &video_ids)
                            .await
                            .map(|id| (id, clean_title))
                            .map_err(|e| format!("Failed to create playlist: {e}"))
                    },
                    AppMessage::PlaylistCreated,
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
                        let result = client
                            .rename_playlist(&pid, &clean_title, Some(&desc))
                            .await
                            .map(|()| "Saved changes".to_owned())
                            .map_err(|e| format!("Could not save the playlist. {e}"));
                        (pid, result)
                    },
                    |(playlist_id, result)| AppMessage::PlaylistEdited {
                        playlist_id,
                        result,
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
        let (actual_pid, actual_vid, title, already_in) = match self.ui.modal.as_mut() {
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
                    (opt.id.clone(), modal_vid.clone(), opt.title.clone(), was_in)
                } else if let Some(opt) = options.iter_mut().find(|o| o.id == arg_video_id) {
                    let was_in = opt.contains;
                    if !was_in {
                        opt.contains = true;
                    }
                    (opt.id.clone(), modal_vid.clone(), opt.title.clone(), was_in)
                } else {
                    (
                        arg_playlist_id,
                        arg_video_id,
                        "the playlist".to_owned(),
                        arg_flag,
                    )
                }
            }
            _ => (
                arg_playlist_id,
                arg_video_id,
                "the playlist".to_owned(),
                arg_flag,
            ),
        };

        if already_in {
            self.push_info_toast(format!("Already in {title}"));
            return Task::none();
        }

        let addition = PlaylistAddition {
            playlist_id: actual_pid,
            title,
            video_ids: vec![actual_vid],
        };
        self.add_to_playlist(addition, false)
    }

    fn add_to_playlist(&mut self, addition: PlaylistAddition, twice: bool) -> Task<AppMessage> {
        self.pages.playlist_changed(&addition.playlist_id);
        let client = self.services.client.clone();
        Task::perform(
            async move {
                // Of several, some may well be in there already
                let twice = twice || addition.video_ids.len() > 1;
                let added = client
                    .add_to_playlist(&addition.playlist_id, &addition.video_ids, twice)
                    .await;
                (addition, added.map_err(|reason| reason.to_string()))
            },
            |(addition, added)| AppMessage::AddedToPlaylist { addition, added },
        )
    }

    fn drop_song(&mut self, drag: Drag, target: DropTarget) -> Task<AppMessage> {
        if drag.items.len() > 1 {
            return self.drop_songs(&drag.items, target);
        }
        let Drag { items, from, .. } = drag;
        let Some(item) = items.into_iter().next() else {
            return Task::none();
        };
        let (place, from) = match (target, from) {
            (DropTarget::NewPlaylist, _) => {
                let video_ids = song_id(&item).map(str::to_owned).into_iter().collect();
                return self.handle_ui(UiMessage::OpenCreatePlaylistModal(video_ids));
            }
            (DropTarget::Playlist { id, title }, _) => {
                let Some(video_id) = song_id(&item).map(str::to_owned) else {
                    return Task::none();
                };
                if !self.require_signed_in_toast("use playlists") {
                    return Task::none();
                }
                // Songs get in there by being liked
                if id == "LM" {
                    let listed = item.like_status.unwrap_or(LikeStatus::Unknown);
                    if self.ui.effective_like(&video_id, listed) == LikeStatus::Like {
                        self.push_info_toast(format!("Already in {title}"));
                        return Task::none();
                    }
                    return self.rate_video(video_id, LikeStatus::Like);
                }
                let addition = PlaylistAddition {
                    playlist_id: id,
                    title,
                    video_ids: vec![video_id],
                };
                return self.add_to_playlist(addition, false);
            }
            (DropTarget::Queue(place), None) => {
                let message = format!("Added to queue: {}", item.title);
                return self.put_in_queue(&item, message, |queue, song| queue.insert(song, place));
            }
            (DropTarget::QueueEnd, None) => {
                return self.handle_ui(UiMessage::AddToQueueItem(item));
            }
            (DropTarget::Queue(place), Some(from)) => (place, from),
            (DropTarget::QueueEnd, Some(from)) => (self.queue.own_end(), from),
            (DropTarget::Cover, _) => return Task::none(),
        };
        // The queue may have changed on the way
        let taken = self.queue.items.get(from);
        let is_same = taken.is_some_and(|taken| Some(taken.track.id.as_str()) == song_id(&item));
        if !is_same || !self.queue.move_before(from, place) {
            return Task::none();
        }
        self.sync_queue_to_ui();
        self.push_integration_snapshot()
    }

    /// An empty queue starts to play, as in Electron.
    fn put_in_queue(
        &mut self,
        item: &Item,
        message: String,
        put: impl FnOnce(&mut QueueManager, QueueItem),
    ) -> Task<AppMessage> {
        let Some(mut queued) = QueueManager::queue_item_from_item(item) else {
            return Task::none();
        };
        self.enrich_track_local(&mut queued.track);
        let was_empty = self.queue.is_empty();
        put(&mut self.queue, queued);
        if was_empty {
            return self.handle_ui(UiMessage::PlayQueueIndex(0));
        }
        self.sync_queue_to_ui();
        self.push_info_toast(message);
        self.push_integration_snapshot()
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
                self.close_site();
                self.identify_as(Identity::default());
                self.ui.modal = None;
                self.push_info_toast("Signed in to YouTube Music");
                self.show_account()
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
        self.ui.lyrics.recall();
        self.light_lyric_at(self.ui.effective_position());
    }

    fn resolve_track_artwork_bytes(&self, track: &Track) -> Option<Vec<u8>> {
        if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty())
            && let Ok(bytes) = std::fs::read(local)
        {
            return Some(bytes);
        }
        for min_size in [600, 320, 240, 0] {
            if let Some(url) = best_thumbnail(&track.thumbnails, min_size)
                && let Some(bytes) = self.picture_bytes(url)
            {
                return Some(bytes);
            }
        }
        track
            .thumbnails
            .iter()
            .rev()
            .find_map(|t| self.picture_bytes(&t.url))
    }

    fn download_current_collection(&mut self) -> Task<AppMessage> {
        let Route::Browse { target } = self.ui.route.clone() else {
            return Task::none();
        };
        match self.ui.current_page.clone() {
            Some(page) => self.download_page(target, page),
            None => Task::none(),
        }
    }

    fn download_collection(&mut self, item: &Item) -> Task<AppMessage> {
        let Some(target) = item.browse.clone() else {
            return Task::none();
        };
        let route = Route::Browse {
            target: target.clone(),
        };
        if self.ui.route == route {
            return self.download_current_collection();
        }
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let title = item.title.clone();
        self.push_info_toast(format!("Preparing {title} for download"));
        Task::perform(
            services::fetch_page_for_route(client, storage, route, false),
            move |result| AppMessage::ListToDownload {
                target: target.clone(),
                title: title.clone(),
                result,
            },
        )
    }

    fn download_page(&mut self, target: BrowseTarget, page: Page) -> Task<AppMessage> {
        if self.ui.config.downloads.offline_mode {
            self.push_error_toast("Turn off Offline mode to download");
            return Task::none();
        }
        let Some(req) = download_request(&target, &page) else {
            self.push_error_toast("No playable tracks to download");
            return Task::none();
        };
        let (title, count) = (req.title.clone(), req.tracks.len());
        if let Err(err) = self.services.downloads.enqueue_collection(req) {
            self.push_error_toast(format!("Could not download {title}. {err}"));
            return Task::none();
        }

        // The page has only as much of a long list as was scrolled to
        if page.more_tracks().is_none() {
            let count = plural(count, "track");
            self.push_info_toast(format!("Downloading {title} ({count})"));
            return Task::none();
        }
        self.push_info_toast(format!("Downloading {title}"));
        self.growing_downloads.insert(target.id.clone());
        Task::perform(
            services::fetch_whole_list(self.services.client.clone(), page),
            move |(page, error)| AppMessage::WholeListLoaded {
                target: target.clone(),
                page,
                error,
            },
        )
    }

    fn download_whole_list(
        &mut self,
        target: &BrowseTarget,
        page: &Page,
        error: Option<String>,
    ) -> Task<AppMessage> {
        // Not if it was cancelled in the meantime
        if !self.growing_downloads.remove(&target.id) {
            return Task::none();
        }
        let Some(req) = download_request(target, page) else {
            return Task::none();
        };
        let (title, count) = (req.title.clone(), req.tracks.len());
        if let Err(err) = self.services.downloads.enqueue_collection(req) {
            self.push_error_toast(format!("Could not download {title}. {err}"));
        } else if let Some(error) = error {
            self.push_error_toast(format!(
                "Only the first {count} tracks of {title} are being downloaded. {error}"
            ));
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

    fn can_loop(&self) -> bool {
        let track = self.ui.player.track.as_ref();
        track.is_some_and(|track| !track.is_live) && !self.ui.is_away()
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
            && !self.ui.is_away()
        {
            self.ui.player.volume = saved;
            self.services.audio.send(AudioCommand::SetVolume(saved));
        }
    }

    /// The button that opens one of them was pressed to close it.
    fn has_just_left_popovers(&mut self) -> bool {
        let left = self.left_popovers.take();
        left.is_some_and(|at| at.elapsed() < Duration::from_millis(400))
    }

    fn is_video_seen(&self) -> bool {
        let look = &self.ui.config.appearance;
        if self.main_window.is_none() {
            return self.ui.miniplayer_open && miniplayer::shows_video(&self.ui);
        }
        if self.ui.stage.open {
            return self.ui.stage_watching();
        }
        look.panel_open && look.panel_tab == PanelTab::Playing && self.ui.shows_video()
    }

    fn sync_audio_spectrum_and_video(&self) {
        let want_spectrum =
            self.main_window.is_some() && (self.ui.stage.open || self.ui.sound.open);
        let want_video = self.is_video_seen();
        self.services
            .audio
            .send(AudioCommand::SetSpectrumActive(want_spectrum));
        self.services
            .audio
            .send(AudioCommand::SetVideoActive(want_video));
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

    /// What cannot be seen from where the palette was opened.
    fn done_from_palette(&self, action: &UiMessage) -> Option<String> {
        let message = match action {
            UiMessage::ApplyEqPreset(id) => {
                let mut presets = self.ui.sound.presets.iter();
                let preset = presets.find(|preset| preset.id == *id)?;
                format!("Equaliser: {}", preset.name)
            }
            UiMessage::PickSpeed(speed) => format!("Playback speed {speed}×"),
            UiMessage::SleepCancel => "Sleep timer cancelled".to_owned(),
            UiMessage::SetAppearanceScheme(scheme) => match scheme {
                AppearanceScheme::System => "Using system theme",
                AppearanceScheme::Dark => "Switched to dark mode",
                AppearanceScheme::Light => "Switched to light mode",
            }
            .to_owned(),
            UiMessage::ToggleColourFromArtwork(true) => {
                "Window colours follow the sleeve".to_owned()
            }
            UiMessage::ToggleColourFromArtwork(false) => "Using one calm palette".to_owned(),
            _ => return None,
        };
        Some(message)
    }

    fn require_signed_in_toast(&mut self, action: &str) -> bool {
        if self.ui.account.signed_in {
            return true;
        }
        self.push_action_toast(
            format!("Sign in to {action}"),
            "Sign in",
            ToastActionKind::OpenSignIn,
        );
        false
    }

    fn push_info_toast(&mut self, message: impl Into<String>) {
        self.push_toast(message.into(), None);
    }

    fn push_error_toast(&mut self, message: impl Into<String>) {
        self.push_toast(message.into(), None);
    }

    fn push_action_toast(
        &mut self,
        message: impl Into<String>,
        action_label: impl Into<String>,
        kind: ToastActionKind,
    ) {
        self.push_toast(message.into(), Some((action_label.into(), kind)));
    }

    /// One that is still there stays longer instead of coming twice.
    fn push_toast(&mut self, message: String, action: Option<(String, ToastActionKind)>) {
        let there = self
            .ui
            .toasts
            .iter()
            .position(|toast| toast.message == message && !toast.is_leaving);
        let toast = match there {
            Some(place) => &mut self.ui.toasts[place],
            None => {
                while self.ui.toasts.len() >= MOST_TOASTS {
                    let oldest = self.ui.toasts[0].id;
                    self.remove_toast(oldest);
                }
                self.next_toast_id = self.next_toast_id.wrapping_add(1).max(1);
                self.ui.toasts.push_mut(Toast {
                    id: self.next_toast_id,
                    message,
                    action_label: None,
                    is_leaving: false,
                })
            }
        };
        let id = toast.id;
        let stays = if action.is_some() {
            TOAST_LIFETIME.mul_f32(1.8)
        } else {
            TOAST_LIFETIME
        };
        let (label, kind) = action.unzip();
        toast.action_label = label;
        self.toast_actions.remove(&id);
        self.toast_actions.extend(kind.map(|kind| (id, kind)));
        self.toast_deadlines.insert(id, Instant::now() + stays);
    }

    fn remove_toast(&mut self, id: u64) {
        self.ui.toasts.retain(|t| t.id != id);
        self.toast_actions.remove(&id);
        self.toast_deadlines.remove(&id);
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
                let cover = image::RgbaImage::from_raw(160, 160, rgba.clone());
                primary_seed = cover.map_or(Seed::DEFAULT, |cover| seed_of(&cover));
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

        let library = [
            ("LM", "Liked Music", "Auto playlist", None),
            ("PL_recap_2026", "2026 Recap", "100 tracks", Some(4)),
            ("PL_deep_focus", "Deep Focus Flow", "58 tracks", Some(3)),
            ("PL_coastal", "Coastal Drive", "36 tracks", Some(5)),
            ("PL_vinyl", "Warm Analog Vinyl", "44 tracks", Some(1)),
        ];
        let listed = |(id, title, about, cover): (&str, &str, &str, Option<u8>)| Item {
            key: format!("lib_{id}"),
            kind: ItemKind::Playlist,
            title: title.to_owned(),
            details: vec![Link {
                text: about.to_owned(),
                browse: None,
            }],
            thumbs: Vec::from_iter(cover.map(|cover| Thumbnail {
                url: format!("verify://cover_{cover}"),
                width: 160,
                height: 160,
            })),
            playlist_id: Some(id.to_owned()),
            browse: Some(BrowseTarget {
                id: format!("VL{id}"),
                params: None,
                kind: Some(ItemKind::Playlist),
            }),
            in_library: Some(true),
            ..Item::default()
        };
        self.ui.sidebar_library.playlists = library.map(listed).into();
        self.ui.lately = vec!["PL_coastal".to_owned()];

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
        self.ui.sound.sleep_left = Some(30);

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
        self.ui.stage.record_angle = 0.72;
        self.ui.stage.words = true;
        self.ui.stage.has_words = true;
        self.ui.config.appearance.record = true;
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
                self.ui.config.appearance.record = true;
                self.ui.stage.words = true;
                self.ui.stage.queue = Slide::default();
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

/// Ends the app. Asked for at once, Windows would only notice with its next event, and without a window none
/// comes. A moment later it is an event itself.
fn leave() -> Task<AppMessage> {
    Task::future(tokio::task::yield_now()).then(|()| iced::exit())
}

fn can_skip_in(track: &Track) -> bool {
    !track.is_live && !is_podcast_track(track)
}

fn batch_tasks(mut tasks: Vec<Task<AppMessage>>) -> Task<AppMessage> {
    match tasks.len() {
        0 => Task::none(),
        1 => tasks.remove(0),
        _ => Task::batch(tasks),
    }
}

/// The id, name and version of each, as the settings list them.
fn shown_companions(apps: Vec<AuthorizedApp>) -> Vec<(String, String, String)> {
    let shown = |app: AuthorizedApp| (app.app_id, app.app_name, app.app_version);
    apps.into_iter().map(shown).collect()
}

/// Once YouTube lists what has just changed, which takes it a moment.
fn playlists_change_soon(changed: Option<String>) -> Task<AppMessage> {
    Task::perform(tokio::time::sleep(LISTED_AFTER), move |()| {
        AppMessage::PlaylistsChanged(changed.clone())
    })
}

fn schedule_verify_step(step: usize, delay_ms: u64) -> Task<AppMessage> {
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        },
        move |()| AppMessage::VerifyStep(step),
    )
}

fn placed(at: Option<Point>) -> window::Position {
    at.map_or(window::Position::Default, window::Position::Specific)
}

/// Where the window is. Windows puts minimised ones far outside, which is no place to remember.
fn whereabouts(id: window::Id) -> Task<AppMessage> {
    window::position(id).and_then(move |at| {
        window::is_minimized(id).then(move |is_minimized| match is_minimized {
            Some(true) => Task::none(),
            _ => Task::done(AppMessage::WindowAt(id, at)),
        })
    })
}

/// Moves the window if it is where no screen is any more, and says whether it had to.
#[cfg(any(windows, target_os = "macos"))]
fn bring_back(id: window::Id) -> Task<AppMessage> {
    window::run(id, |window| {
        native_window(window).is_some_and(ytmusic_integrations::screens::bring_back)
    })
    .map(move |had_to_move| AppMessage::WindowPlaced(id, had_to_move))
}

/// The desktop sees to that by itself.
#[cfg(not(any(windows, target_os = "macos")))]
fn bring_back(id: window::Id) -> Task<AppMessage> {
    Task::done(AppMessage::WindowPlaced(id, false))
}

#[cfg(any(windows, target_os = "macos"))]
fn native_window(window: &dyn window::Window) -> Option<isize> {
    use window::raw_window_handle::RawWindowHandle;
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(window) => Some(window.hwnd.get()),
        RawWindowHandle::AppKit(window) => Some(window.ns_view.as_ptr() as isize),
        _ => None,
    }
}

fn main_window_settings(size: Size, maximized: bool) -> window::Settings {
    window::Settings {
        size,
        min_size: Some(Size::new(560.0, 420.0)),
        maximized,
        decorations: false,
        icon: create_app_icon(),
        platform_specific: platform_window_settings(),
        exit_on_close_request: false,
        ..window::Settings::default()
    }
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
        HotkeySlot::Shuffle => hotkeys.shuffle = value,
        HotkeySlot::Repeat => hotkeys.repeat = value,
    }
}

fn current_entropy_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    nanos ^ 0xA076_1D64_78BD_642F
}

/// Asks for the songs of an album or a playlist, as far as `page` has them.
fn download_request(target: &BrowseTarget, page: &Page) -> Option<DownloadCollectionRequest> {
    let tracks: Vec<DownloadTrackRequest> = page
        .tracks()
        .iter()
        .filter_map(download_track_request_from_item)
        .collect();
    if tracks.is_empty() {
        return None;
    }
    let header = page.header.as_ref();
    Some(DownloadCollectionRequest {
        id: target.id.clone(),
        playlist_id: header.and_then(|h| h.playlist_id.clone()),
        kind: header
            .map(|h| h.kind)
            .or(target.kind)
            .unwrap_or(ItemKind::Playlist),
        title: header
            .map(|h| h.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Collection".to_owned()),
        subtitle: header
            .and_then(|h| {
                h.subtitle
                    .clone()
                    .or_else(|| h.by.first().map(|link| link.text.clone()))
            })
            .unwrap_or_default(),
        thumb_url: header
            .and_then(|h| best_thumbnail(&h.thumbs, 400))
            .map(str::to_owned),
        tracks,
    })
}

/// "1 track", "2 tracks"
fn plural(count: usize, noun: &str) -> String {
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{end}")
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
        thumbs: verify_thumb(cover),
        duration: Some(dur.to_owned()),
        plays: Some("4.2M plays".to_owned()),
        video_id: Some(id.to_owned()),
        playlist_id: Some("PL_late_night".to_owned()),
        play: Some(WatchEndpoint {
            video_id: Some(id.to_owned()),
            playlist_id: Some("PL_late_night".to_owned()),
            params: None,
            index: None,
        }),
        like_status: Some(like),
        in_library: Some(true),
        ..Item::default()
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
        thumbs: verify_thumb(cover),
        browse: Some(BrowseTarget {
            id: id.to_owned(),
            params: None,
            kind: Some(kind),
        }),
        in_library: Some(true),
        ..Item::default()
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
        thumbs: verify_thumb(cover),
        playlist_id: Some(id.to_owned()),
        browse: Some(BrowseTarget {
            id: id.to_owned(),
            params: None,
            kind: Some(ItemKind::Playlist),
        }),
        ..Item::default()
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
            tooltip: format!("{label} 2026"),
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
        hidden_podcasts: 0,
        earlier_seconds: total_seconds / 2,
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
        owners: Vec::new(),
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

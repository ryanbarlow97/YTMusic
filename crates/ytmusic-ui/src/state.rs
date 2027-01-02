use crate::card::CardLook;
use crate::image_cache::ImageCache;
use crate::menus::{MenuAbout, MenuState};
use crate::overlays::lyric_card::CardMaker;
use crate::selection::Selection;
use crate::theme::{Palette, Seed};
use crate::widgets::ahead::Hints;
use crate::widgets::crossing::{Crossing, Step};
use crate::widgets::drag::{Drag, Drags, DropTarget};
use crate::widgets::overlays::{ModalKind, Privacy};
use crate::widgets::page_scroll::Places;
use crate::widgets::slide::Slide;
use crate::widgets::toasts::Toast;
use crate::widgets::track_table::{SortDir, TrackSort};
use iced::Point;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use ytmusic_audio::{SpectrumFrame, VideoScreen};
use ytmusic_core::{
    Account, AccountInfo, AppConfig, AppearanceScheme, AudioQuality, BrowseTarget, CastDevice,
    Chip, DownloadQuality, DownloadSnapshot, DownloadedCollection, EqPreset, Identity, Item,
    ItemKind, LikeStatus, ListeningSummary, Lyrics, Page, PanelTab, PinnedItem, PlayerSnapshot,
    Route, SearchSuggestion, SettingsTab, SidebarLibraryTab, StatsRange, TrayIconStyle, UpdateInfo,
    VideoQuality, VideoType, WatchEndpoint, active_line_index,
};

const LYRICS_LEAD_SECS: f64 = 0.18;

/// A line on the card in the Playing tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewLine {
    pub text: String,
    pub is_now: bool,
}

/// Active lyrics view state for the currently playing track.
#[derive(Debug, Clone, Default)]
pub struct LyricsState {
    pub video_id: Option<String>,
    pub loading: bool,
    pub lyrics: Option<Lyrics>,
    /// The last song's lines on the card, which stay until the new ones are there.
    pub before: Vec<PreviewLine>,
    pub offset_secs: f64,
    pub active_line: Option<usize>,
    /// Goes up each time someone reading ahead should be taken back to the line being sung.
    pub recalled: u64,
}

impl LyricsState {
    /// The line being sung at `position_secs`. A touch early, so it is lit when the first word lands.
    pub fn line_at(&self, position_secs: f64) -> Option<usize> {
        let lines = &self.lyrics.as_ref()?.lines;
        active_line_index(lines, position_secs + LYRICS_LEAD_SECS, self.offset_secs)
    }

    /// When the next line after the one at `position_secs` is lit.
    pub fn next_line_at(&self, position_secs: f64) -> Option<f64> {
        let lines = &self.lyrics.as_ref()?.lines;
        let next = lines.get(self.line_at(position_secs).map_or(0, |line| line + 1))?;
        Some(next.start_secs - LYRICS_LEAD_SECS - self.offset_secs)
    }

    /// The line being sung at `position_secs` and the three after it.
    pub fn preview(&self, position_secs: f64) -> Vec<PreviewLine> {
        const LINES: usize = 4;
        let Some(lyrics) = &self.lyrics else {
            return if self.loading {
                self.before.clone()
            } else {
                Vec::new()
            };
        };
        if lyrics.lines.is_empty() {
            let plain = lyrics.plain.as_deref().unwrap_or_default();
            return plain
                .lines()
                .filter(|line| !line.is_empty())
                .take(LINES)
                .map(|line| PreviewLine {
                    text: line.to_owned(),
                    is_now: true,
                })
                .collect();
        }
        let now = self.active_line.or_else(|| self.line_at(position_secs));
        let first = now
            .unwrap_or(0)
            .min(lyrics.lines.len().saturating_sub(LINES));
        lyrics
            .lines
            .iter()
            .enumerate()
            .skip(first)
            .take(LINES)
            .map(|(index, line)| PreviewLine {
                text: if line.text.trim().is_empty() {
                    "♪".to_owned()
                } else {
                    line.text.clone()
                },
                is_now: lyrics.unsure || now == Some(index),
            })
            .collect()
    }

    /// By how many seconds the lines are shown later than they are timed.
    pub fn shift(&self) -> f64 {
        let shift = -self.offset_secs;
        if shift.is_finite() && shift.abs() >= 0.005 {
            shift
        } else {
            0.0
        }
    }

    pub fn recall(&mut self) {
        self.recalled = self.recalled.wrapping_add(1);
    }
}

/// Active Sound Panel UI state (mirrors `config.sound` + live A–B loop & sleep timer).
#[derive(Debug, Clone, Default)]
pub struct SoundUiState {
    pub open: bool,
    pub presets: Vec<EqPreset>,
    pub saving_preset: bool,
    pub new_preset_name: String,
    pub loop_a: Option<f64>,
    pub loop_b: Option<f64>,
    /// So many minutes until the music stops.
    pub sleep_left: Option<u32>,
    pub sleep_end_of_track: bool,
}

/// Where else the music can play.
#[derive(Debug, Clone, Default)]
pub struct CastUiState {
    /// The list of devices is there.
    pub open: bool,
    /// None can be looked for.
    pub is_cut_off: bool,
    pub devices: Vec<CastDevice>,
    /// The one that was chosen and does not play yet.
    pub starting: Option<CastDevice>,
    /// That one asks on its screen whether it may.
    pub has_to_allow: bool,
    /// The one that plays.
    pub on: Option<CastDevice>,
}

/// Stage (fullscreen immersive Now Playing) UI state.
#[derive(Debug, Clone)]
pub struct StageState {
    pub open: bool,
    /// The window fills the whole screen.
    pub full: bool,
    /// Nobody has touched the pointer for a while.
    pub resting: bool,
    /// How much of the bars at the top and the bottom is there, from 0 to 1.
    pub bars: f32,
    /// Lyrics are wanted, whether or not there are any.
    pub words: bool,
    /// Lyrics are there. Between two songs this stays as it was until it is known of the new one.
    pub has_words: bool,
    pub queue: Slide,
    pub crossing: Crossing,
    /// Someone reads along for a while without giving up on videos.
    pub reading: bool,
    /// The sizes of the video are there to choose from.
    pub choosing: bool,
    pub record_angle: f32,
    /// How fast the record turns, as a share of its full speed.
    pub record_speed: f32,
    pub prev_glow: [[f32; 4]; 3],
    pub target_glow: [[f32; 4]; 3],
    pub glow_blend: f32,
    /// Previous track's `8x8` blurred sleeve color grid for `FlowShader` crossfades.
    pub prev_flow_grid: Option<[[f32; 4]; 64]>,
    /// Active track's `8x8` blurred sleeve color grid for `FlowShader` ink-in-water sampling.
    pub target_flow_grid: Option<[[f32; 4]; 64]>,
}

impl Default for StageState {
    fn default() -> Self {
        Self {
            open: false,
            full: false,
            resting: false,
            bars: 1.0,
            words: true,
            has_words: false,
            queue: Slide::default(),
            crossing: Crossing::default(),
            reading: false,
            choosing: false,
            record_angle: 0.0,
            record_speed: 0.0,
            prev_glow: [[0.12, 0.10, 0.10, 1.0]; 3],
            target_glow: [[0.12, 0.10, 0.10, 1.0]; 3],
            glow_blend: 1.0,
            prev_flow_grid: None,
            target_flow_grid: None,
        }
    }
}

impl StageState {
    /// Whether the window shows it, which it does a frame after it opens.
    pub fn is_shown(&self) -> bool {
        self.open != (self.crossing.step == Step::Leaving)
    }
}

/// Sidebar library browser state (Playlists, Albums, and Artists tabs + inline filter).
#[derive(Debug, Clone, Default)]
pub struct SidebarLibraryState {
    pub tab: SidebarLibraryTab,
    pub playlists: Vec<Item>,
    pub albums: Vec<Item>,
    pub artists: Vec<Item>,
    pub loading: bool,
    pub filtering: bool,
    pub filter: String,
}

impl SidebarLibraryState {
    /// Returns the items for the currently selected sidebar library tab.
    pub fn active_items(&self) -> &[Item] {
        match self.tab {
            SidebarLibraryTab::Playlists => &self.playlists,
            SidebarLibraryTab::Albums => &self.albums,
            SidebarLibraryTab::Artists => &self.artists,
        }
    }
}

/// Search box dropdown & suggestions state.
#[derive(Debug, Clone, Default)]
pub struct SearchUiState {
    pub input: String,
    pub focused: bool,
    pub suggestions: Vec<SearchSuggestion>,
    pub history: Vec<String>,
    /// The row below the box that the keyboard or the pointer is at.
    pub chosen: Option<usize>,
}

/// Listening stats view state.
#[derive(Debug, Clone, Default)]
pub struct ListeningUiState {
    pub range: StatsRange,
    pub include_podcasts: bool,
    pub loading: bool,
    pub summary: ListeningSummary,
}

/// Collection / Downloads local filtering & sorting state.
#[derive(Debug, Clone, Default)]
pub struct CollectionUiState {
    pub filter: String,
    /// The field for the filter is there, even if it is empty.
    pub filtering: bool,
    pub sort: TrackSort,
    pub dir: SortDir,
    pub loading_more: bool,
    /// The whole description is shown.
    pub about_open: bool,
    /// The buttons above the list are scrolled away, and the bar has taken their place.
    pub is_away: bool,
}

/// Integration status & health shown in Settings -> Integrations / About.
#[derive(Debug, Clone, Default)]
pub struct IntegrationsUiState {
    pub media_controls_err: Option<String>,
    pub discord_err: Option<String>,
    pub tray_err: Option<String>,
    pub hotkeys_err: Option<String>,
    pub lastfm_err: Option<String>,
    pub lastfm_connected: bool,
    pub lastfm_auth_pending: bool,
    pub companion_err: Option<String>,
    pub companion_apps: Vec<(String, String, String)>, // (app_id, app_name, app_version)
    pub accepts_companions: bool,
    pub recording_hotkey: Option<HotkeySlot>,
    pub autostart_enabled: bool,
    pub update_checking: bool,
    pub update_info: Option<UpdateInfo>,
    pub update_status: Option<String>,
    pub update_step: UpdateStep,
}

/// How far the update that was found is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStep {
    #[default]
    Found,
    Loading,
    /// It is there once the app starts again.
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeySlot {
    PlayPause,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
    Mute,
    Like,
    Dislike,
    Shuffle,
    Repeat,
}

impl HotkeySlot {
    pub const ALL: [Self; 10] = [
        Self::PlayPause,
        Self::Next,
        Self::Previous,
        Self::Like,
        Self::Dislike,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::Mute,
        Self::Shuffle,
        Self::Repeat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "Play or pause",
            Self::Next => "Next track",
            Self::Previous => "Previous track",
            Self::VolumeUp => "Volume up",
            Self::VolumeDown => "Volume down",
            Self::Mute => "Mute",
            Self::Like => "Like",
            Self::Dislike => "Dislike",
            Self::Shuffle => "Shuffle",
            Self::Repeat => "Repeat",
        }
    }
}

pub(crate) const NARROW: f32 = 1080.0;

/// Read-only application state passed into all `ytmusic-ui` view functions.
#[derive(Debug, Clone)]
pub struct UiState {
    pub route: Route,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub config: AppConfig,
    pub account: AccountInfo,
    /// All that the session can switch to.
    pub accounts: Vec<Account>,
    /// Whether the YouTube Music page can have a window of its own.
    pub has_site_window: bool,
    /// Why the listener's stylesheet changes nothing.
    pub stylesheet_problem: Option<&'static str>,
    /// How this window is drawn, whatever the settings say by now.
    pub is_without_card: bool,
    /// The page is in the colours of its own sleeve.
    pub palette: Palette,
    /// Everything else is in those of the song that is playing.
    pub shell_palette: Palette,
    pub page_seed: Seed,
    pub track_seed: Seed,
    pub system_dark: bool,
    pub anim_time: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,

    // Page data & cache
    pub page_loading: bool,
    /// How long it has been loading, in seconds.
    pub page_waited: f32,
    /// The picture of what was clicked, until its page is there.
    pub page_cover: Option<String>,
    /// Where the pages of the history are scrolled to.
    pub places: Places,
    pub page_error: Option<String>,
    /// YouTube cannot be reached.
    pub is_cut_off: bool,
    pub current_page: Option<Page>,
    pub related_page: Option<Page>,
    pub related_loading: bool,
    pub pins: Vec<PinnedItem>,
    pub images: ImageCache,
    /// Cover URL currently lighting the main-window / miniplayer room ambient backdrop.
    pub current_ambient_url: Option<String>,
    /// Previous room ambient cover URL for smooth crossfading.
    pub prev_room_ambient_url: Option<String>,
    /// Room ambient crossfade progress (`0.0` = previous, `1.0` = current).
    pub room_ambient_blend: f32,
    /// Cover URL currently lighting the top 640px faded wash of the active browse/collection page.
    pub page_ambient_url: Option<String>,
    /// What lights the page is on its way. Until then, it is in the light of the window.
    pub page_awaits_light: bool,

    // Live playback & audio state
    pub player: PlayerSnapshot,
    pub scrub_preview_secs: Option<f64>,
    /// The second of the song that the pointer is at on the bar in the dock.
    pub seek_hover: Option<f64>,
    pub volume_popover_open: bool,
    pub spectrum: SpectrumFrame,
    /// The video of the song, once it has a picture.
    pub video: Option<VideoScreen>,

    // Sub-states
    pub sidebar_library: SidebarLibraryState,
    pub search: SearchUiState,
    pub lyrics: LyricsState,
    pub sound: SoundUiState,
    pub cast: CastUiState,
    pub stage: StageState,
    pub listening: ListeningUiState,
    pub collection: CollectionUiState,
    /// Those of the home page, while what one of them leads to is on its way.
    pub kept_chips: Vec<Chip>,
    /// The ids of the lists and albums that were played last, the newest first.
    pub lately: Vec<String>,
    pub selection: Selection,
    /// The row of the queue that the keyboard is at.
    pub queue_at: Option<usize>,
    pub downloads: DownloadSnapshot,
    pub integrations: IntegrationsUiState,

    // Floating windows & overlays
    pub window_maximized: bool,
    pub miniplayer_open: bool,
    pub miniplayer_size: (f32, f32),
    pub miniplayer_hovered: bool,
    /// How far its controls have come up.
    pub miniplayer_shown: f32,
    /// Where no window can ask to stay above the others.
    pub is_wayland: bool,
    pub menu: Option<MenuState>,
    pub drag: Option<Drag>,
    /// The lyric card that someone is making.
    pub card: Option<CardMaker>,
    /// Where it was last seen in the main window.
    pub pointer: Cell<Point>,
    /// Where the menu of the button goes that was let go last.
    pub menu_spot: Cell<Option<Point>>,
    pub modal: Option<ModalKind>,
    pub command_palette_open: bool,
    pub command_palette_query: String,
    pub command_palette_selected_id: Option<String>,
    pub shortcut_sheet_open: bool,
    pub toasts: Vec<Toast>,

    // Quick lookup maps for track states (e.g. optimistic likes)
    pub like_overrides: HashMap<String, LikeStatus>,
}

impl Default for UiState {
    fn default() -> Self {
        let config = AppConfig::default();
        let palette = Palette::build(Seed::DEFAULT, true);
        Self {
            route: Route::Home,
            can_go_back: false,
            can_go_forward: false,
            config,
            account: AccountInfo::default(),
            accounts: Vec::new(),
            has_site_window: false,
            stylesheet_problem: None,
            is_without_card: false,
            palette,
            shell_palette: palette,
            page_seed: Seed::DEFAULT,
            track_seed: Seed::DEFAULT,
            system_dark: true,
            anim_time: 0.0,
            viewport_w: 1380.0,
            viewport_h: 880.0,
            page_loading: false,
            page_waited: 0.0,
            page_cover: None,
            places: Places::default(),
            page_error: None,
            is_cut_off: false,
            current_page: None,
            related_page: None,
            related_loading: false,
            pins: Vec::new(),
            images: ImageCache::new(),
            current_ambient_url: None,
            prev_room_ambient_url: None,
            room_ambient_blend: 1.0,
            page_ambient_url: None,
            page_awaits_light: false,
            player: PlayerSnapshot::default(),
            scrub_preview_secs: None,
            seek_hover: None,
            volume_popover_open: false,
            spectrum: SpectrumFrame::default(),
            video: None,
            sidebar_library: SidebarLibraryState::default(),
            search: SearchUiState::default(),
            lyrics: LyricsState::default(),
            sound: SoundUiState::default(),
            cast: CastUiState::default(),
            stage: StageState::default(),
            listening: ListeningUiState::default(),
            collection: CollectionUiState::default(),
            kept_chips: Vec::new(),
            lately: Vec::new(),
            selection: Selection::default(),
            queue_at: None,
            downloads: DownloadSnapshot::default(),
            integrations: IntegrationsUiState::default(),
            window_maximized: false,
            miniplayer_open: false,
            miniplayer_size: (320.0, 320.0),
            miniplayer_hovered: false,
            miniplayer_shown: 0.0,
            is_wayland: false,
            menu: None,
            drag: None,
            card: None,
            pointer: Cell::new(Point::ORIGIN),
            menu_spot: Cell::new(None),
            modal: None,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected_id: None,
            shortcut_sheet_open: false,
            toasts: Vec::new(),
            like_overrides: HashMap::new(),
        }
    }
}

impl UiState {
    /// Too narrow for the names in the sidebar, and for the panel to be beside the page.
    #[must_use]
    pub fn is_narrow(&self) -> bool {
        self.viewport_w <= NARROW
    }

    /// Returns effective like status for a video (respecting optimistic overrides).
    pub fn effective_like(&self, video_id: &str, fallback: LikeStatus) -> LikeStatus {
        self.like_overrides
            .get(video_id)
            .copied()
            .unwrap_or(fallback)
    }

    pub fn is_music_video(&self) -> bool {
        self.player
            .track
            .as_ref()
            .is_some_and(|track| track.video_type == VideoType::MusicVideo)
    }

    /// Whether the song has a video and videos are wanted.
    pub fn shows_video(&self) -> bool {
        self.config.playback.show_video_by_default && self.is_music_video() && !self.is_away()
    }

    /// Whether the music plays on another device.
    pub fn is_away(&self) -> bool {
        self.cast.on.is_some()
    }

    /// Whether the full screen player shows the video of the song.
    pub fn stage_watching(&self) -> bool {
        self.shows_video() && !self.stage.reading
    }

    /// Whether the full screen player shows the lyrics.
    pub fn stage_words(&self) -> bool {
        self.stage.words && self.stage.has_words && !self.stage_watching()
    }

    pub fn is_track_current(&self, video_id: &str) -> bool {
        self.player.track.as_ref().is_some_and(|t| t.id == video_id)
    }

    /// Whether it plays, or will as soon as the sound is there.
    pub fn is_playing(&self) -> bool {
        use ytmusic_core::PlaybackState::{Buffering, Loading, Playing};
        matches!(self.player.state, Playing | Buffering | Loading)
    }

    /// The song is wanted, but its sound is not there yet.
    pub fn is_waiting(&self) -> bool {
        use ytmusic_core::PlaybackState::{Buffering, Loading};
        matches!(self.player.state, Buffering | Loading)
    }

    /// Whether what plays was started from this one of the downloads.
    pub fn is_playing_from(&self, list: &DownloadedCollection) -> bool {
        let playing = self.player.playlist_id.as_deref();
        playing.is_some_and(|id| id == list.id || list.playlist_id.as_deref() == Some(id))
    }

    /// What the play button of an album or a playlist in the downloads does.
    pub fn play_downloaded(&self, list: &DownloadedCollection) -> UiMessage {
        if self.is_playing_from(list) {
            return UiMessage::TogglePlayPause;
        }
        UiMessage::PlayDownloadedCollection {
            collection_id: Some(list.id.clone()),
            shuffle: false,
        }
    }

    pub fn is_track_downloaded(&self, video_id: &str) -> bool {
        self.downloads.tracks.contains_key(video_id)
    }

    pub fn is_pinned(&self, browse_id: &str) -> bool {
        self.pins
            .iter()
            .any(|p| p.id == browse_id || p.browse.id == browse_id)
    }

    /// For what stands in for a page that is loading. Like in Electron, it is only there for those that
    /// take their time, and fades in.
    pub fn skeleton_palette(&self) -> Palette {
        const PATIENCE: f32 = 0.18;
        const FADE: f32 = 0.3;
        let shown = ((self.page_waited - PATIENCE) / FADE).clamp(0.0, 1.0);
        Palette {
            ink: self.palette.ink.scale_alpha(shown),
            ..self.palette
        }
    }

    pub fn effective_position(&self) -> f64 {
        self.scrub_preview_secs.unwrap_or(self.player.position_secs)
    }
}

impl UiMessage {
    pub fn open_page(target: &BrowseTarget) -> Self {
        Self::OpenBrowse(target.clone())
    }

    /// What a click that plays something does when that is a music video. `large` is for a click on the card,
    /// and not on its play button.
    pub fn watching(self, large: bool) -> Self {
        match self {
            Self::PlayItem {
                item,
                context_items,
                playlist_id,
            } if item.kind == ItemKind::Video => Self::WatchVideo {
                item,
                context_items,
                playlist_id,
                large,
            },
            other => other,
        }
    }
}

impl Drags for UiMessage {
    fn picked_up(item: &Item) -> Self {
        Self::DragStart {
            item: item.clone(),
            from: None,
        }
    }
}

impl Hints for UiMessage {
    fn hint(&self) -> Option<Self> {
        match self {
            Self::OpenBrowse(target) => Some(Self::Hint(Route::Browse {
                target: target.clone(),
            })),
            Self::Navigate(route) => Some(Self::Hint(route.clone())),
            _ => None,
        }
    }
}

/// Unified UI message enum shared by all views, shell chrome, Stage, Miniplayer, and `ytmusic-app`.
#[derive(Debug, Clone)]
pub enum UiMessage {
    // Navigation & Chrome
    Navigate(Route),
    OpenBrowse(BrowseTarget),
    SelectChip(BrowseTarget),
    GoBack,
    GoForward,
    RefreshPage,
    LoadMorePage,
    /// What has this name, for a row that the keyboard went to.
    ScrollBy(&'static str, f32),
    /// There is not much left below on the page.
    NearTheEnd,
    LoadPictures(Vec<String>),
    /// The pointer rests on what opens this page.
    Hint(Route),
    /// The pointer is on this sleeve, which lights the page from now on.
    LightPage(String),
    ToggleSidebarSlim,
    /// The width that the pointer asks for while it drags a pane.
    ResizeSidebar(f32),
    /// This much wider, and never down to the covers.
    NudgeSidebar(f32),
    ResizePanel(f32),
    PanesResized,
    SidebarSetTab(SidebarLibraryTab),
    SidebarToggleFilter,
    SidebarFilterChanged(String),
    ToggleSidePanel,
    SelectPanelTab(PanelTab),
    /// Opens the side panel there, or closes it if that is what it shows.
    TogglePanelTab(PanelTab),
    OpenStage(bool),
    ToggleMiniplayer,
    ToggleMiniplayerAlwaysOnTop,
    OpenUrlExternal(String),

    // Frameless Window Controls
    WindowDrag,
    WindowDragResize(iced::window::Direction),
    WindowMinimize,
    WindowToggleMaximize,
    WindowClose,
    WindowShowSystemMenu,
    MiniplayerDrag,
    MiniplayerHovered(bool),
    MiniplayerDragResize(iced::window::Direction),

    // Search
    SearchInputChanged(String),
    SearchFocusChanged(bool),
    SearchSubmit,
    SearchPickSuggestion(String),
    SearchPickItem(Item),
    SearchRemoveHistory(String),
    SearchClearHistory,
    SearchChoose(Option<usize>),

    // Playback & Transport
    TogglePlayPause,
    NextTrack,
    PreviousTrack,
    ScrubPreview(f64),
    SeekCommit(f64),
    SeekHover(Option<f64>),
    SetVolume(f32),
    CommitVolume,
    ToggleMute,
    /// Where there is no room for the volume in the dock, it opens above its button.
    ShowVolume(bool),
    ToggleShuffle,
    CycleRepeat,
    PlayItem {
        item: Item,
        /// Shared, as every row of a list carries it.
        context_items: Arc<[Item]>,
        playlist_id: Option<String>,
    },
    /// Plays a music video where it can be seen: large, or in the side panel.
    WatchVideo {
        item: Item,
        context_items: Arc<[Item]>,
        playlist_id: Option<String>,
        large: bool,
    },
    PlayWatchEndpoint(WatchEndpoint),
    PlayCollection {
        shuffle: bool,
    },
    PlayQueueIndex(usize),
    PlayNextItem(Item),
    AddToQueueItem(Item),
    QueueMoveItem {
        from: usize,
        to: usize,
    },
    QueueRemoveIndex(usize),
    /// Where the keyboard is in the queue.
    QueueGoTo(usize),
    QueueClearUpcoming,
    SaveQueueAsPlaylist,

    // Dragging Songs
    /// `from` is its place in the queue, if it was taken from there.
    DragStart {
        item: Item,
        from: Option<usize>,
    },
    DragOver(Option<DropTarget>),
    DragDrop(Option<DropTarget>),
    StartRadio(WatchEndpoint),
    ToggleVideo,

    // Library, Likes, Subscriptions & Pins
    ToggleLikeCurrent,
    ToggleDislikeCurrent,
    ToggleLikeVideo(String, LikeStatus),
    ToggleSaveCollection,
    ToggleSubscribeArtist,
    TogglePinCurrentHeader,
    TogglePinItem(Item),
    /// With the songs to put in it.
    OpenCreatePlaylistModal(Vec<String>),
    OpenRenamePlaylistModal {
        playlist_id: String,
        title: String,
        description: String,
    },
    OpenAddToPlaylistModal {
        video_id: String,
        title: String,
    },
    RequestDeletePlaylist {
        playlist_id: String,
        title: String,
    },
    /// With what they are called in there.
    RemoveFromCurrentPlaylist(Vec<(String, String)>),

    // Several songs at once
    PickSong {
        key: String,
        range: bool,
    },
    PickSongs(Vec<String>),
    /// With the keyboard.
    GoToSong {
        key: String,
        range: bool,
    },
    /// The keyboard goes on from this one.
    PointAtSong(String),
    /// The menu of a song in a table, which is picked by that.
    OpenSongMenu(Item),
    QueueSongs {
        items: Vec<Item>,
        next: bool,
    },
    DownloadSongs(Vec<Item>),
    LikeSongs(Vec<Item>),

    // Collection & Track Table
    CollectionFilterChanged(String),
    CollectionFilterOpened(bool),
    CollectionSortClicked(TrackSort),
    CollectionAbout(bool),
    CollectionAway(bool),

    // Lyrics & Lyric Card
    LyricsSeekToLine(usize),
    /// Shows the lines so many seconds later, or earlier if it is negative.
    LyricsShift(f64),
    LyricsResetOffset,
    /// Starts a lyric card with this line of the lyrics.
    MakeCard(Option<usize>),
    PickCardLine(usize),
    LookOfCard(CardLook),
    CopyCard,
    SaveCard,
    CloseCard,
    LyricsLineUpAt(usize),

    // Sound Panel, EQ, A-B Loop & Sleep Timer
    ToggleSoundPanel,
    ToggleDevices,
    /// On the device with this id, or on this computer.
    PlayOn(Option<String>),
    /// A click beside the sound panel or the volume.
    LeavePopovers,
    LookForYouTube,
    ToggleEqualiser(bool),
    SetEqBand(usize, f32),
    CommitEq,
    ApplyEqPreset(String),
    ResetEq,
    StartSaveEqPreset,
    CancelSaveEqPreset,
    NewEqPresetNameChanged(String),
    ConfirmSaveEqPreset,
    DeleteCustomEqPreset(String),
    ToggleEvenLoudness(bool),
    SetSpeed(f32),
    CommitSpeed,
    PickSpeed(f32),
    ResetSpeed,
    ToggleKeepPitch(bool),
    ToggleRatioVolume(bool),
    ToggleSpeakerFill(bool),
    LoopSetA,
    LoopSetB,
    LoopClear,
    SleepSetMinutes(u32),
    SleepSetEndOfTrack,
    SleepCancel,

    // Stage
    StageToggleLyrics,
    StageToggleQueueDrawer,
    /// The window was drawn as it was for the last time.
    StageLeft,
    StageArrived,
    StageToggleRecord,
    StageToggleFull,
    StageToggleSizes,
    StagePressVideo,
    StageDoublePressVideo,
    StagePointerActivity,

    // Listening Stats (Note: NO Clear mechanic!)
    ListeningSetRange(StatsRange),
    ListeningToggleIncludePodcasts(bool),

    // Downloads & Offline Mode
    DownloadTrack(Item),
    DownloadCurrentCollection,
    /// Of an album or a playlist that does not have to be open.
    DownloadCollection(Item),
    RetryDownload(String),
    /// Shows the file in its folder.
    RevealDownload(String),
    ToggleSongInLibrary(Item),
    RemoveDownloadedTrack(String),
    RemoveDownloadedCollection(String),
    CancelDownloadTrack(String),
    CancelDownloadCollection(String),
    CancelAllDownloads,
    PauseDownloads,
    ResumeDownloads,
    RetryFailedDownloads,
    ClearFailedDownloads,
    PlayDownloadedTrack {
        video_id: String,
        collection_id: Option<String>,
    },
    PlayDownloadedCollection {
        collection_id: Option<String>,
        shuffle: bool,
    },
    ChooseDownloadsFolder,
    OpenDownloadsFolder,
    SetDownloadQuality(DownloadQuality),
    ToggleOfflineMode(bool),
    TogglePreferDownloaded(bool),

    // Auth
    OpenSignInModal,
    SignOut,
    SignInImportBrowser(usize),
    SignInLaunchWebview,
    SignInToggleAdvanced,
    SignInCookieChanged(String),
    SignInCookieSubmit,
    OpenSystemBrowserSignIn,

    // Settings
    SelectSettingsTab(SettingsTab),
    SetAppearanceScheme(AppearanceScheme),
    ToggleColourFromArtwork(bool),
    SetTrayIconStyle(TrayIconStyle),
    SetAudioQuality(AudioQuality),
    SetVideoQuality(VideoQuality),
    ToggleContinueWhereLeftOff(bool),
    ToggleContinuePaused(bool),
    SetCrossfade(u8),
    ToggleSkipNonMusic(bool),
    ToggleHideToTray(bool),
    ToggleStartOnBoot(bool),
    ToggleStartInTray(bool),
    ToggleNotifyOnTrackChange(bool),
    ToggleMediaControls(bool),
    ToggleDiscordPresence(bool),
    ToggleDiscordButtons(bool),
    DiscordTryAgain,
    ToggleLastFm(bool),
    LastFmApiKeyChanged(String),
    LastFmApiSecretChanged(String),
    LastFmStartAuth,
    LastFmFinishAuth,
    LastFmDisconnect,
    ToggleCompanionServer(bool),
    ToggleOtherDevices(bool),
    AcceptCompanions(bool),
    ToggleCompanionWebPages(bool),
    CompanionRevokeApp(String),
    CompanionRespondPairing {
        code: String,
        allow: bool,
    },
    StartRecordHotkey(HotkeySlot),
    ClearHotkey(HotkeySlot),
    SetZoom(u16),
    SetLastFmPercent(u8),
    ToggleProgressInTaskbar(bool),
    AskClearDownloads,
    LookForDownloadHelper,
    ReloadPlayer,
    CheckForUpdatesNow,
    InstallUpdate,
    ToggleInstallUpdates(bool),
    RestartApp,
    SwitchAccount(Identity),
    OpenSite,
    ToggleStylesheet(bool),
    ChooseStylesheet,
    ToggleWithoutCard(bool),

    // Overlays, Context Menu, Modals, Palette, Toasts
    OpenMenu(MenuAbout),
    CloseMenu,
    /// The menu beside the first one, with the playlists that a song can go into.
    MenuShowPlaylists(bool),
    MenuFilterPlaylists(String),
    /// Chooses the row that the keyboard is at.
    MenuPressSelected,
    AddToPlaylist {
        playlist_id: String,
        title: String,
        video_ids: Vec<String>,
    },
    CopyLink(String),
    CopyLyricLine(String),
    CloseModal,
    ConfirmModal,
    ModalPlaylistTitleChanged(String),
    ModalPlaylistDescriptionChanged(String),
    ModalPlaylistPrivacyChanged(Privacy),
    ModalPlaylistSubmit,
    ModalPlaylistFilterChanged(String),
    ModalToggleTrackInPlaylist {
        playlist_id: String,
        video_id: String,
        currently_contains: bool,
    },
    OpenCommandPalette,
    CloseCommandPalette,
    CommandPaletteQueryChanged(String),
    /// Marks a command, for the pointer and the arrow keys.
    CommandPaletteHover(String),
    /// Closes the palette and runs a command.
    CommandPaletteRun(String),
    ToggleShortcutSheet,
    ToastAction(u64),
    CopyText(String),
    Noop,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::LyricLine;

    #[test]
    fn the_card_shows_the_line_being_sung_and_the_next_ones() {
        let line = |second: u32| ytmusic_core::LyricLine {
            start_secs: f64::from(second * 10),
            end_secs: f64::from(second * 10 + 10),
            text: if second == 3 {
                String::new()
            } else {
                format!("Line {second}")
            },
        };
        let mut lyrics = LyricsState {
            lyrics: Some(Lyrics {
                lines: (1..=6).map(line).collect(),
                plain: None,
                source: None,
                borrowed: false,
                unsure: false,
            }),
            ..LyricsState::default()
        };
        let texts = |lyrics: &LyricsState, at| {
            let shown = lyrics.preview(at);
            let now = shown.iter().position(|line| line.is_now);
            (
                shown.into_iter().map(|line| line.text).collect::<Vec<_>>(),
                now,
            )
        };
        assert_eq!(texts(&lyrics, 0.0).1, None);
        let (shown, now) = texts(&lyrics, 21.0);
        assert_eq!(shown, ["Line 2", "♪", "Line 4", "Line 5"]);
        assert_eq!(now, Some(0));
        // The last lines stay together
        assert_eq!(texts(&lyrics, 61.0).1, Some(3));

        // The next song's lyrics are not there yet
        lyrics.before = lyrics.preview(21.0);
        lyrics.lyrics = None;
        assert!(lyrics.preview(0.0).is_empty());
        lyrics.loading = true;
        assert_eq!(texts(&lyrics, 0.0).0.len(), 4);
    }

    #[test]
    fn next_line_is_lit_when_it_says() {
        let line = |start_secs: f64| LyricLine {
            start_secs,
            end_secs: start_secs + 2.0,
            text: "la".into(),
        };
        let lyrics = LyricsState {
            lyrics: Some(Lyrics {
                lines: vec![line(10.0), line(14.5)],
                plain: None,
                source: None,
                borrowed: false,
                unsure: false,
            }),
            offset_secs: 1.0,
            ..LyricsState::default()
        };
        for (position, line) in [(0.0, 0), (9.0, 1)] {
            let next = lyrics.next_line_at(position).unwrap();
            assert_ne!(lyrics.line_at(next - 0.02), Some(line));
            assert_eq!(lyrics.line_at(next), Some(line));
        }
        assert_eq!(lyrics.next_line_at(14.0), None);
    }
}

use crate::app::SiteNews;
use crate::instance::Call;
use crate::services;
use ::image::RgbaImage;
use iced::widget::image;
use iced::{Point, Size, keyboard, theme, window};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use ytmusic_audio::{AudioEvent, AudioSource};
use ytmusic_auth::AuthCookies;
use ytmusic_cast::CastEvent;
use ytmusic_core::{
    Account, AccountInfo, BrowseTarget, CastDevice, DownloadSnapshot, ListeningSummary, Lyrics,
    Mark, Page, ParsedQueue, PlaylistOption, ResolvedStream, Route, SearchSuggestion,
    SidebarLibraryTab, StatsRange, UpdateInfo,
};
use ytmusic_integrations::IntegrationEvent;
use ytmusic_ui::UiMessage;
use ytmusic_ui::image_cache::Light;

/// Songs that go into a playlist, with the name of that one.
#[derive(Debug, Clone)]
pub struct PlaylistAddition {
    pub playlist_id: String,
    pub title: String,
    pub video_ids: Vec<String>,
}

/// Top-level Iced application message combining UI actions, OS/window events,
/// async backend results, and live audio/integration streams.
#[derive(Debug, Clone)]
pub enum AppMessage {
    Ui(UiMessage),

    // Window & system lifecycle
    WindowOpened(window::Id),
    /// This one has drawn a picture. Only told while another is to close after it.
    WindowDrawn(window::Id),
    /// What Windows calls the main window.
    #[cfg(windows)]
    NativeWindow(isize),
    WindowResized(window::Id, Size),
    /// Whether it has the keyboard now.
    WindowFocused(window::Id, bool),
    /// It is open, and whether it had to be moved to be within reach.
    WindowPlaced(window::Id, bool),
    WindowMoved(window::Id),
    WindowAt(window::Id, Point),
    WindowMaximizedChecked(bool),
    WindowCloseRequested(window::Id),
    WindowClosed(window::Id),
    SystemThemeDetected(theme::Mode),
    ModifiersHeld(keyboard::Modifiers),
    KeyPressed(keyboard::Key, keyboard::Modifiers),
    AnimationTick(Instant),
    PeriodicTick(Instant),

    // Live background streams
    Audio(AudioEvent),
    /// From the device that was asked for with this number.
    Cast(u64, CastEvent),
    DeviceFound(CastDevice),
    Integration(IntegrationEvent),
    DownloadsSnapshot(DownloadSnapshot),

    // Async API & catalog results
    PageLoaded {
        generation: u64,
        route: Route,
        result: Result<Page, String>,
    },
    MoreLoaded {
        generation: u64,
        section: Option<usize>,
        result: Result<Page, String>,
    },
    /// All songs of a list that is being downloaded, and what went wrong if some are missing.
    WholeListLoaded {
        target: BrowseTarget,
        page: Page,
        error: Option<String>,
    },
    RelatedLoaded {
        video_id: String,
        result: Result<Page, String>,
    },
    /// Whether YouTube can be reached.
    Connection(bool),
    /// Once this has been in the search box for a moment.
    SuggestFor(String),
    SuggestionsLoaded {
        query: String,
        result: Result<Vec<SearchSuggestion>, String>,
    },
    /// Something that only counts while the account is the one it was asked for with.
    OfAccount(u64, Box<AppMessage>),
    AccountLoaded(AccountInfo),
    AccountsLoaded(Vec<Account>),
    /// From the window with the YouTube Music page, unless it is to close.
    Site(Arc<AtomicBool>, SiteNews),
    SidebarLibraryLoaded {
        tab: SidebarLibraryTab,
        result: Result<Page, String>,
    },
    QueueLoaded {
        generation: u64,
        parsed: ParsedQueue,
    },
    /// The page of an album or a playlist that is not open.
    ListToDownload {
        target: ytmusic_core::BrowseTarget,
        title: String,
        result: Result<Page, String>,
    },
    /// All songs of a list, to be played next or last.
    ListForQueue {
        title: String,
        next: bool,
        items: Result<Vec<ytmusic_core::QueueItem>, String>,
    },
    SongInLibrary {
        item: ytmusic_core::Item,
        saved: bool,
        result: Result<(), String>,
    },
    /// More songs for the queue that has this number, and how to get those after them.
    QueueGrew {
        queue: u64,
        items: Vec<ytmusic_core::QueueItem>,
        token: Option<String>,
    },
    /// Whether there is a connection, after a song could not be played.
    YouTubeAnswered {
        generation: u64,
        is_there: bool,
    },
    StreamResolved {
        generation: u64,
        video_id: String,
        result: Result<(AudioSource, Option<ResolvedStream>), String>,
    },
    /// Where the next song can be played from, before its turn.
    NextFound {
        generation: u64,
        result: Result<(AudioSource, Option<ResolvedStream>), String>,
    },
    MarksFound {
        generation: u64,
        marks: Result<Vec<Mark>, String>,
    },
    LyricsLoaded {
        video_id: String,
        lyrics: Option<Lyrics>,
        offset_secs: f64,
    },
    ImageFetched {
        url: String,
        bytes: Result<Vec<u8>, services::NoPicture>,
    },
    /// The sizes of a video, for a song that plays already.
    VideoFound {
        generation: u64,
        result: Result<ytmusic_core::ResolvedStream, String>,
    },
    /// No second click has followed on the first.
    VideoPressed(u64),
    /// A picture is on the graphics card, or there is no window for it.
    PictureReady {
        url: String,
        ready: Option<Result<image::Allocation, image::Error>>,
    },
    LightReady {
        url: String,
        light: Option<Arc<Light>>,
    },
    PlaylistOptionsLoaded {
        video_id: String,
        result: Result<Vec<PlaylistOption>, String>,
    },
    /// Whether it was, or is there already.
    AddedToPlaylist {
        addition: PlaylistAddition,
        added: Result<bool, String>,
    },
    /// The app was started again, perhaps with a link or a command.
    StartedAgain(Call),
    LookForTray,
    /// The name or the songs of a playlist were changed.
    PlaylistEdited {
        playlist_id: String,
        result: Result<String, String>,
    },
    /// An album or a playlist was put in the library, or taken out.
    CollectionSaved {
        playlist_id: String,
        saved: bool,
        is_album: bool,
        result: Result<(), String>,
    },
    AlbumsChanged,
    /// Where the lyrics of a song and what is related to it are.
    TabsLoaded {
        generation: u64,
        parsed: ParsedQueue,
    },
    /// One of them, or which there are.
    PlaylistsChanged(Option<String>),
    /// What the open playlist is like now.
    PlaylistRenewed {
        route: Route,
        result: Result<Page, String>,
    },
    /// The id and the name of a new playlist.
    PlaylistCreated(Result<(String, String), String>),
    PlaylistDeleted {
        playlist_id: String,
        result: Result<String, String>,
    },
    QueuedByCompanion {
        index: usize,
        items: Vec<ytmusic_core::QueueItem>,
    },
    AcceptedLongEnough(u64),
    MutationFinished {
        result: Result<String, String>,
        refresh_page: bool,
    },
    ListeningLoaded {
        range: StatsRange,
        include_podcasts: bool,
        summary: ListeningSummary,
    },

    // Auth, Integrations, Dialogs & Exports
    SignInFinished(Result<AuthCookies, String>),
    LastFmTokenReady(Result<(String, String), String>),
    LastFmSessionReady(Result<(String, String), String>),
    LookForUpdates,
    UpdateCheckFinished(Result<Option<UpdateInfo>, String>),
    UpdateInstalled(Result<(), String>),
    StylesheetPicked(Option<PathBuf>),
    /// What is in the file, if it can be read. Once at first, and then after every change.
    StylesheetRead(Option<String>),
    DownloadsDirPicked(Option<PathBuf>),
    CardDrawn {
        turn: u64,
        picture: Arc<RgbaImage>,
        small: image::Handle,
    },
    CardReady {
        turn: u64,
        shown: Result<image::Allocation, image::Error>,
    },
    CardCopied(Result<(), String>),
    /// Whether someone said where to.
    CardSaved(Result<bool, String>),

    // Visual verification screenshot capture (--verify-screenshots)
    VerifyStep(usize),
    ScreenshotCaptured {
        name: String,
        screenshot: window::Screenshot,
    },
}

use crate::services;
use iced::{Size, keyboard, theme, window};
use std::path::PathBuf;
use std::time::Instant;
use ytmusic_audio::AudioEvent;
use ytmusic_auth::AuthCookies;
use ytmusic_core::{
    AccountInfo, DownloadSnapshot, ListeningSummary, Lyrics, Page, ParsedQueue, PlaylistOption,
    ResolvedStream, Route, SearchSuggestion, SidebarLibraryTab, StatsRange, UpdateInfo,
};
use ytmusic_integrations::IntegrationEvent;
use ytmusic_ui::UiMessage;

/// Top-level Iced application message combining UI actions, OS/window events,
/// async backend results, and live audio/integration streams.
#[derive(Debug, Clone)]
pub enum AppMessage {
    Ui(UiMessage),

    // Window & system lifecycle
    WindowOpened(window::Id),
    WindowResized(window::Id, Size),
    WindowMaximizedChecked(bool),
    WindowCloseRequested(window::Id),
    WindowClosed(window::Id),
    SystemThemeDetected(theme::Mode),
    KeyPressed(keyboard::Key, keyboard::Modifiers),
    AnimationTick(Instant),
    PeriodicTick(Instant),

    // Live background streams
    Audio(AudioEvent),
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
        result: Result<Page, String>,
    },
    RelatedLoaded {
        video_id: String,
        result: Result<Page, String>,
    },
    SuggestionsLoaded {
        query: String,
        result: Result<Vec<SearchSuggestion>, String>,
    },
    AccountLoaded(AccountInfo),
    SidebarLibraryLoaded {
        tab: SidebarLibraryTab,
        result: Result<Page, String>,
    },
    QueueLoaded {
        generation: u64,
        parsed: ParsedQueue,
    },
    StreamResolved {
        generation: u64,
        video_id: String,
        result: Result<(ytmusic_audio::AudioSource, Option<ResolvedStream>), String>,
    },
    LyricsLoaded {
        video_id: String,
        lyrics: Option<Lyrics>,
        offset_secs: f64,
    },
    ImageFetched {
        url: String,
        bytes: Result<Vec<u8>, services::NoPicture>,
        is_track_cover: bool,
        is_page_cover: bool,
        page_gen: u64,
    },
    PlaylistOptionsLoaded {
        video_id: String,
        result: Result<Vec<PlaylistOption>, String>,
    },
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
    UpdateCheckFinished(Result<Option<UpdateInfo>, String>),
    DownloadsDirPicked(Option<PathBuf>),
    LyricCardSaved(Result<String, String>),

    // Visual verification screenshot capture (--verify-screenshots)
    VerifyStep(usize),
    ScreenshotCaptured {
        name: String,
        screenshot: window::Screenshot,
    },
}

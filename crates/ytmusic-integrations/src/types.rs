use ytmusic_core::{LikeStatus, RepeatMode};

/// Events produced by OS integrations (MPRIS/SMTC/MediaRemote, tray, hotkeys, companion API)
/// and consumed by the main application loop.
#[derive(Debug, Clone)]
pub enum IntegrationEvent {
    Play,
    Pause,
    TogglePlayPause,
    Stop,
    Next,
    Previous,
    SeekTo(f64),
    SeekBy(f64),
    SetVolume(f32),
    VolumeDelta(f32),
    ToggleMute,
    SetRepeat(RepeatMode),
    CycleRepeat,
    ToggleShuffle,
    SetLike(LikeStatus),
    ToggleLike,
    ToggleDislike,
    PlayQueueIndex(usize),
    PlayVideo {
        video_id: String,
        playlist_id: Option<String>,
    },
    ShowMainWindow,
    /// Shows the window, or hides it if it is there.
    ToggleMainWindow,
    ToggleMiniplayer,
    QuitApp,
    CompanionAuthRequested {
        app_id: String,
        app_name: String,
        app_version: String,
        code: String,
    },
}

/// Companion server pairing prompt decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingDecision {
    Allow,
    Deny,
}

/// Snapshot of which integrations are active or errored (never crashes the app).
#[derive(Debug, Clone, Default)]
pub struct IntegrationHealth {
    pub media_controls: Option<String>,
    pub discord: Option<String>,
    pub tray: Option<String>,
    pub hotkeys: Option<String>,
    pub lastfm: Option<String>,
    pub companion: Option<String>,
}

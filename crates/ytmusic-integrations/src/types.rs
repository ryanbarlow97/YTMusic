use crate::companion::AuthorizedApp;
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
    SetShuffle(bool),
    SetLike(LikeStatus),
    ToggleLike,
    ToggleDislike,
    PlayQueueIndex(usize),
    PlayVideo {
        video_id: Option<String>,
        playlist_id: Option<String>,
    },
    /// Puts a song or a whole playlist into the queue, before what is at `index` now.
    QueueAdd {
        video_id: Option<String>,
        playlist_id: Option<String>,
        index: usize,
    },
    QueueRemove(usize),
    QueueMove {
        from: usize,
        to: usize,
    },
    ShowMainWindow,
    /// Shows the window, or hides it if it is there.
    ToggleMainWindow,
    /// What is wrong with the tray, or nothing if the app is in it now.
    TrayChecked(Option<String>),
    QuitApp,
    CompanionAuthRequested {
        app_name: String,
        code: String,
    },
    /// The app with this code has its answer, or doesn't wait for one any more.
    CompanionAuthOver {
        code: String,
    },
    CompanionsChanged(Vec<AuthorizedApp>),
    /// Why Discord cannot be reached, or nothing once it can be or does not have to be.
    DiscordChanged(Option<String>),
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
    pub tray: Option<String>,
    pub hotkeys: Option<String>,
    pub lastfm: Option<String>,
    pub companion: Option<String>,
}

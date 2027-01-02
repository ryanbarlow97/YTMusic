use std::path::PathBuf;
use ytmusic_core::{LEVEL_BANDS, PlaybackState, SoundSettings};

/// Input source for the native audio engine.
#[derive(Debug, Clone)]
pub enum AudioSource {
    /// Local downloaded audio file on disk (zero network, instant seek).
    LocalFile { path: PathBuf, video_id: String },
    /// Remote HTTPS audio stream with optional HTTP headers and total byte length.
    RemoteUrl {
        url: String,
        headers: Vec<(String, String)>,
        content_length: Option<u64>,
        ext_hint: Option<String>,
        video_id: String,
    },
}

impl AudioSource {
    pub fn video_id(&self) -> &str {
        match self {
            Self::LocalFile { video_id, .. } | Self::RemoteUrl { video_id, .. } => video_id,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::LocalFile { .. })
    }
}

/// What plays after the song that plays now.
#[derive(Debug, Clone)]
pub struct NextSong {
    /// It goes by this number once it has begun.
    pub generation: u64,
    pub source: AudioSource,
    pub start_secs: f64,
    /// How long both are heard together, if they are long enough for that.
    pub fade_secs: u8,
}

/// Optional A–B loop boundaries in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoopBounds {
    pub a_secs: f64,
    pub b_secs: f64,
}

/// Where the pictures of a video come from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoSource {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// More than 1080 lines.
    pub tall: bool,
    /// The address of a small size, which is there sooner. It fills in until the other one has caught up.
    pub quick: Option<String>,
}

/// Why there is no video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoTrouble {
    NoFfmpeg,
    /// It takes longer to read than it lasts.
    TooSlow,
    Stream(String),
}

/// Live spectrum & onset energy pushed from the audio engine for RecordPlayer / Stage / SoundPanel.
#[derive(Debug, Clone, Copy)]
pub struct SpectrumFrame {
    /// 48 log-spaced frequency bands in `[0.0, 1.0]` (`36 Hz .. 15 kHz`).
    pub bands: [f32; LEVEL_BANDS],
    /// Smoothly tracked bass/onset kick energy in `[0.0, 1.0]` (never flares on track start silence).
    pub kick: f32,
    /// Overall RMS energy in `[0.0, 1.0]`.
    pub rms: f32,
}

impl Default for SpectrumFrame {
    fn default() -> Self {
        Self {
            bands: [0.0; LEVEL_BANDS],
            kick: 0.0,
            rms: 0.0,
        }
    }
}

/// Events emitted by the audio engine to the UI & OS integration layer.
/// Never spams identical progress ticks while paused.
#[derive(Debug, Clone)]
pub enum AudioEvent {
    StateChanged {
        generation: u64,
        state: PlaybackState,
    },
    Progress {
        generation: u64,
        /// How many times it was sent elsewhere until then.
        seeks: u64,
        position_secs: f64,
        duration_secs: f64,
        is_live: bool,
    },
    /// The song of a `PreloadNext` followed on the one before, and is heard now.
    NextBegan {
        /// The one before.
        generation: u64,
        next: u64,
    },
    /// The song is over, and there was none that could follow.
    TrackEnded {
        generation: u64,
        video_id: String,
    },
    Spectrum(SpectrumFrame),
    /// A video has its first picture, at the start and after each jump.
    VideoReady {
        generation: u64,
    },
    VideoLost {
        generation: u64,
        trouble: VideoTrouble,
    },
    Error {
        generation: u64,
        message: String,
    },
}

/// Commands accepted by the audio engine.
#[derive(Debug, Clone)]
pub enum AudioCommand {
    Load {
        generation: u64,
        source: AudioSource,
        video: Option<VideoSource>,
        autoplay: bool,
        start_secs: f64,
    },
    /// Opens the song that follows by itself when this one is over, without a pause.
    PreloadNext(Option<NextSong>),
    Play,
    Pause,
    Stop,
    Seek {
        generation: u64,
        secs: f64,
    },
    SetVolume(f32),
    SetMuted(bool),
    ApplySound(SoundSettings),
    SetLoop(Option<LoopBounds>),
    SetSpectrumActive(bool),
    SetVideoActive(bool),
    /// Another video for the song that plays, or its first. The sound goes on.
    SetVideo {
        generation: u64,
        video: Option<VideoSource>,
    },
}

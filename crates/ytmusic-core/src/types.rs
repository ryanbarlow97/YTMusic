use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

// ---------------------------------------------------------------------------
// Music Catalog & Navigation Types (Clean-Room Normalized Model)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thumbnail {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BrowseTarget {
    pub id: String,
    pub params: Option<String>,
    pub kind: Option<ItemKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEndpoint {
    pub video_id: Option<String>,
    pub playlist_id: Option<String>,
    pub params: Option<String>,
    pub index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Endpoint {
    Watch(WatchEndpoint),
    Browse(BrowseTarget),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub text: String,
    pub browse: Option<BrowseTarget>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Song,
    Video,
    Episode,
    Album,
    Playlist,
    Artist,
    Podcast,
    Mood,
    #[default]
    Other,
}

impl ItemKind {
    pub fn is_playable_track(self) -> bool {
        matches!(self, Self::Song | Self::Video | Self::Episode)
    }

    pub fn is_collection(self) -> bool {
        matches!(self, Self::Album | Self::Playlist | Self::Podcast)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionLayout {
    Tracks,
    Cards,
    Feature,
    Grid,
    Moods,
    Message,
}

/// Which way something goes in a chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trend {
    Up,
    Down,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Stable cross-section identity key (never depends on per-section index).
    pub key: String,
    pub kind: ItemKind,
    pub title: String,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
    pub details: Vec<Link>,
    pub thumbs: Vec<Thumbnail>,
    pub duration: Option<String>,
    pub plays: Option<String>,
    pub explicit: bool,
    pub unavailable: bool,
    pub video_id: Option<String>,
    pub playlist_id: Option<String>,
    pub set_video_id: Option<String>,
    pub play: Option<WatchEndpoint>,
    pub shuffle: Option<WatchEndpoint>,
    pub radio: Option<WatchEndpoint>,
    pub browse: Option<BrowseTarget>,
    pub like_status: Option<LikeStatus>,
    pub in_library: Option<bool>,
    pub library_tokens: Option<(String, String)>,
    /// Of a mood, as `0xRRGGBB`. Other pages have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<u32>,
    /// Its place in a chart or on an album, if YouTube says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<Trend>,
}

impl Item {
    /// When it came out. It is one of the details.
    pub fn year(&self) -> Option<&str> {
        let is_digit = |letter: u8| letter.is_ascii_digit();
        let is_year = |word: &&str| {
            let of_our_time = word.starts_with("19") || word.starts_with("20");
            of_our_time && word.len() == 4 && word.bytes().all(is_digit)
        };
        let mut details = self.details.iter().map(|link| link.text.trim());
        details.find(is_year)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub key: String,
    pub title: Option<String>,
    pub strapline: Option<String>,
    pub text: Option<String>,
    pub layout: SectionLayout,
    pub items: Vec<Item>,
    pub more: Option<BrowseTarget>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chip {
    pub text: String,
    pub selected: bool,
    pub browse: BrowseTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub id: String,
    pub subscribed: bool,
    pub subscriber_count: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub by: Vec<Link>,
    pub by_thumbs: Vec<Thumbnail>,
    pub facts: Vec<String>,
    pub thumbs: Vec<Thumbnail>,
    pub playlist_id: Option<String>,
    pub play: Option<WatchEndpoint>,
    pub shuffle: Option<WatchEndpoint>,
    pub radio: Option<WatchEndpoint>,
    pub editable: bool,
    pub saved: Option<bool>,
    pub channel: Option<ChannelInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Page {
    pub header: Option<Header>,
    pub chips: Vec<Chip>,
    pub sections: Vec<Section>,
    pub continuation: Option<String>,
}

impl Page {
    /// What to ask for to get more of the page, and the section it belongs to if it is not the page itself.
    pub fn more(&self) -> Option<(Option<usize>, String)> {
        let of_section = self
            .sections
            .iter()
            .enumerate()
            .find_map(|(place, section)| Some((Some(place), section.continuation.clone()?)));
        of_section.or_else(|| Some((None, self.continuation.clone()?)))
    }

    /// Where the songs of an album or a playlist are. Any list after it is something else, like the songs that
    /// YouTube suggests for a playlist of one's own.
    fn list(&self) -> Option<usize> {
        self.sections
            .iter()
            .position(|section| section.layout == SectionLayout::Tracks)
    }

    /// The songs of an album or a playlist, as far as they are loaded.
    pub fn tracks(&self) -> &[Item] {
        self.list().map_or(&[], |list| &self.sections[list].items)
    }

    /// Like [`Self::more`], for the songs only.
    pub fn more_tracks(&self) -> Option<(Option<usize>, String)> {
        self.more()
            .filter(|(section, _)| section.is_some() && *section == self.list())
    }

    /// Takes a song out of the list.
    pub fn take_out(&mut self, video_id: &str, set_video_id: &str) {
        if let Some(place) = self.list() {
            self.sections[place].items.retain(|item| {
                item.video_id.as_deref() != Some(video_id)
                    || item.set_video_id.as_deref() != Some(set_video_id)
            });
        }
    }

    /// Takes the header and the songs of a playlist from `fresh`, and leaves what follows them alone. Without all
    /// of its songs only the header is new.
    pub fn renew(&mut self, mut fresh: Self) {
        let place = self.list();
        let (Some(place), Some(new)) = (place, fresh.list()) else {
            *self = fresh;
            return;
        };
        self.header = fresh.header;
        let new = fresh.sections.swap_remove(new);
        if new.continuation.is_some() {
            return;
        }
        // A suggestion that was taken is none any more
        let is_new = |item: &Item| {
            let mut songs = new.items.iter();
            item.video_id.is_some() && songs.any(|song| song.video_id == item.video_id)
        };
        for section in &mut self.sections[place + 1..] {
            if section.layout == SectionLayout::Tracks {
                section.items.retain(|item| !is_new(item));
            }
        }
        self.sections[place] = new;
    }

    /// Adds what came for [`Self::more`], and notes how it goes on. An empty answer is the end.
    pub fn add(&mut self, section: Option<usize>, more: Page) {
        let Some(place) = section else {
            self.continuation = more.continuation.filter(|_| !more.sections.is_empty());
            let header = self.header.as_ref();
            let is_collection = header.is_some_and(|header| header.kind.is_collection());
            // What comes to a playlist without songs are not its songs
            let is_empty_list = is_collection
                && self.sections.is_empty()
                && more.sections.iter().any(|new| new.title.is_some());
            if is_empty_list {
                self.sections.push(Section {
                    key: "shelf:none".to_owned(),
                    title: None,
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: Vec::new(),
                    more: None,
                    continuation: None,
                });
            }
            for mut new in more.sections {
                // Songs that are suggested go on with others in their place, for ever
                let is_suggested = is_collection && new.title.is_some();
                if new.continuation == self.continuation || is_suggested {
                    new.continuation = None;
                }
                match self.sections.last_mut() {
                    Some(last) if new.title.is_none() && last.layout == new.layout => {
                        last.items.extend(new.items);
                        last.continuation = new.continuation;
                    }
                    _ => self.sections.push(new),
                }
            }
            return;
        };
        if let Some(section) = self.sections.get_mut(place) {
            let before = section.items.len();
            section
                .items
                .extend(more.sections.into_iter().flat_map(|new| new.items));
            section.continuation = more.continuation.filter(|_| section.items.len() > before);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistOption {
    pub id: String,
    pub title: String,
    pub thumbs: Vec<Thumbnail>,
    pub contains: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSuggestion {
    pub text: String,
    pub item: Option<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AccountInfo {
    pub signed_in: bool,
    pub name: Option<String>,
    pub handle: Option<String>,
    pub avatar: Option<String>,
    pub premium: bool,
}

/// Which of the accounts of a session is meant. A session can have several Google accounts, and each of
/// them several channels.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Identity {
    /// The place of the Google account in the session.
    pub account: u32,
    /// A channel other than the account's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// An account that the session can switch to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub identity: Identity,
    pub name: String,
    /// Its handle, or the address of the Google account.
    pub handle: Option<String>,
}

// ---------------------------------------------------------------------------
// Playback, Queue, Lyrics & Audio Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoType {
    #[default]
    Unknown,
    MusicAudio,
    MusicVideo,
    MusicUploaded,
    PodcastEpisode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LikeStatus {
    #[default]
    Unknown,
    Dislike,
    Indifferent,
    Like,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    None,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::None => Self::All,
            Self::All => Self::One,
            Self::One => Self::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Repeat off",
            Self::All => "Repeat all",
            Self::One => "Repeat one",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    #[default]
    Stopped,
    Loading,
    Playing,
    Paused,
    Buffering,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub author: String,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
    pub channel_id: Option<String>,
    pub duration_seconds: u32,
    pub thumbnails: Vec<Thumbnail>,
    pub like_status: LikeStatus,
    pub video_type: VideoType,
    pub is_live: bool,
    pub local_path: Option<String>,
    pub local_cover_path: Option<String>,
    pub playlist_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub track: Track,
    pub set_video_id: Option<String>,
    /// Alternative counterpart (e.g. Song ↔ Music Video version of the same track).
    pub counterpart_id: Option<String>,
    pub is_automix: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PlayerSnapshot {
    pub track: Option<Track>,
    pub playlist_id: Option<String>,
    pub state: PlaybackState,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub queue: Vec<QueueItem>,
    pub current_index: Option<usize>,
    pub is_local: bool,
    pub stream_codec: Option<String>,
    pub stream_bitrate_kbps: Option<u32>,
    /// The size of the video that is shown.
    pub stream_video_quality: Option<String>,
    /// The sizes it can be shown in, from the best down.
    #[serde(default)]
    pub video_sizes: Vec<VideoSize>,
    /// From where to where nothing plays, as it is not music. In order.
    #[serde(default)]
    pub left_out: Vec<(f64, f64)>,
}

impl PlayerSnapshot {
    /// How much music there is up to `position_secs`.
    pub fn music_before(&self, position_secs: f64) -> f64 {
        let left_out = self.left_out.iter();
        let left_out = left_out.map(|(from, to)| (position_secs.min(*to) - from).max(0.0));
        position_secs - left_out.sum::<f64>()
    }
}

/// Where a track stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub video_id: String,
    pub position_secs: f64,
    /// 0 if it is not known, or has no end.
    pub duration_secs: f64,
}

impl Place {
    /// With less than this left, a track is as good as over.
    const LEFT_SECS: f64 = 10.0;

    /// Where it goes on after a restart.
    pub fn start_secs(&self) -> f64 {
        if self.duration_secs - self.position_secs >= Self::LEFT_SECS {
            self.position_secs.max(0.0)
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub primary_start_ms: u64,
    pub counterpart_start_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    pub plain: Option<String>,
    pub source: Option<String>,
    /// True when borrowed from the studio song for a music video.
    pub borrowed: bool,
    /// True when borrowed without automatic segment/SponsorBlock alignment, and for plain text found
    /// without knowing YouTube's counterpart.
    pub unsure: bool,
}

// ---------------------------------------------------------------------------
// Sound, Quality, Downloads, Appearance & App Configuration
// ---------------------------------------------------------------------------

pub const EQ_FREQUENCIES: [f32; 10] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const LEVEL_BANDS: usize = 48;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqPreset {
    pub id: String,
    pub name: String,
    pub gains: [f32; 10],
    pub custom: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundSettings {
    pub equaliser: bool,
    pub even_loudness: bool,
    pub gains: [f32; 10],
    pub speed: f32,
    pub keep_pitch: bool,
    /// Clean cubic gain curve applied after compressor & FFT meter.
    pub ratio_volume: bool,
    /// Every speaker of a surround setup plays stereo music.
    #[serde(default)]
    pub speaker_fill: bool,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            equaliser: false,
            even_loudness: false,
            gains: [0.0; 10],
            speed: 1.0,
            keep_pitch: true,
            ratio_volume: false,
            speaker_fill: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AudioQuality {
    Low,
    Normal,
    #[default]
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoQuality {
    /// The best there is.
    #[default]
    Auto,
    /// As sharp as the window can show.
    Fitting,
    P4320,
    P2880,
    P2160,
    P1440,
    P1080,
    P720,
    P480,
    P360,
    P240,
    P144,
}

impl VideoQuality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Highest",
            Self::Fitting => "Automatic",
            Self::P4320 => "4320p (8K)",
            Self::P2880 => "2880p (5K)",
            Self::P2160 => "2160p (4K)",
            Self::P1440 => "1440p",
            Self::P1080 => "1080p",
            Self::P720 => "720p",
            Self::P480 => "480p",
            Self::P360 => "360p",
            Self::P240 => "240p",
            Self::P144 => "144p",
        }
    }

    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::Auto | Self::Fitting => None,
            Self::P4320 => Some(4320),
            Self::P2880 => Some(2880),
            Self::P2160 => Some(2160),
            Self::P1440 => Some(1440),
            Self::P1080 => Some(1080),
            Self::P720 => Some(720),
            Self::P480 => Some(480),
            Self::P360 => Some(360),
            Self::P240 => Some(240),
            Self::P144 => Some(144),
        }
    }

    /// Its name without how else such a size is known.
    pub fn short_label(self) -> &'static str {
        self.label().split(" (").next().unwrap_or_default()
    }

    /// The one that is called by this many lines.
    pub fn of_lines(lines: u32) -> Option<Self> {
        [
            Self::P4320,
            Self::P2880,
            Self::P2160,
            Self::P1440,
            Self::P1080,
            Self::P720,
            Self::P480,
            Self::P360,
            Self::P240,
            Self::P144,
        ]
        .into_iter()
        .find(|quality| quality.max_height() == Some(lines))
    }

    /// The size to show out of `sizes`, which go from the best down, in a window of `window_lines`.
    pub fn pick(self, sizes: &[VideoSize], window_lines: u32) -> Option<&VideoSize> {
        // Past this no screen shows more, and it is a lot of work
        const ENOUGH: u32 = 2160;
        let no_larger_than = |lines| sizes.iter().find(|size| size.lines <= lines);
        match self {
            Self::Auto => no_larger_than(ENOUGH),
            Self::Fitting => sizes.iter().rev().find(|size| size.lines >= window_lines),
            _ => no_larger_than(self.max_height()?),
        }
        .or(match self {
            Self::Fitting => sizes.first(),
            _ => sizes.last(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct QualitySettings {
    pub audio: AudioQuality,
    pub video: VideoQuality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DownloadQuality {
    #[default]
    Best,
    High,
    Normal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSettings {
    pub directory: Option<String>,
    pub quality: DownloadQuality,
    pub offline_mode: bool,
    pub prefer_downloaded: bool,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            directory: None,
            quality: DownloadQuality::Best,
            offline_mode: false,
            prefer_downloaded: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceScheme {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrayIconStyle {
    #[default]
    Auto,
    White,
    Black,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppearanceSettings {
    pub scheme: AppearanceScheme,
    pub colour_from_artwork: bool,
    /// The listener's own stylesheet, and whether it counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stylesheet: Option<String>,
    #[serde(default)]
    pub use_stylesheet: bool,
    /// The processor draws instead of the graphics card.
    #[serde(default)]
    pub without_card: bool,
    /// How large everything is, in percent.
    #[serde(default = "full_size")]
    pub zoom: u16,
    pub tray_icon_style: TrayIconStyle,
    pub sidebar_width: f32,
    pub sidebar_slim: bool,
    pub panel_width: f32,
    /// Someone dragged the panes to these widths.
    #[serde(default)]
    pub widths_chosen: bool,
    pub panel_open: bool,
    pub panel_tab: PanelTab,
    /// The full screen player shows a record instead of the sleeve.
    #[serde(default)]
    pub record: bool,
    /// What the sidebar lists.
    #[serde(default)]
    pub library_tab: SidebarLibraryTab,
    /// Podcasts count on the listening page.
    #[serde(default)]
    pub podcasts_counted: bool,
}

fn full_size() -> u16 {
    100
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            scheme: AppearanceScheme::Dark,
            colour_from_artwork: true,
            stylesheet: None,
            use_stylesheet: false,
            without_card: false,
            zoom: full_size(),
            tray_icon_style: TrayIconStyle::Auto,
            sidebar_width: 280.0,
            sidebar_slim: false,
            panel_width: 348.0,
            widths_chosen: false,
            panel_open: true,
            panel_tab: PanelTab::Playing,
            record: false,
            library_tab: SidebarLibraryTab::Playlists,
            podcasts_counted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PanelTab {
    #[default]
    Playing,
    Queue,
    Lyrics,
    Related,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackSettings {
    pub continue_where_left_off: bool,
    pub continue_paused: bool,
    pub progress_in_taskbar: bool,
    pub hide_to_tray_on_close: bool,
    pub start_on_boot: bool,
    /// Without opening the window then.
    #[serde(default)]
    pub start_in_tray: bool,
    pub notify_on_track_change: bool,
    pub show_video_by_default: bool,
    /// For how many seconds a song fades into the next one.
    #[serde(default)]
    pub crossfade_secs: u8,
    /// Whether the parts of a video that are marked as not music are left out.
    #[serde(default)]
    pub skip_non_music: bool,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            continue_where_left_off: true,
            continue_paused: true,
            progress_in_taskbar: true,
            hide_to_tray_on_close: true,
            start_on_boot: false,
            start_in_tray: false,
            notify_on_track_change: false,
            show_video_by_default: true,
            crossfade_secs: 0,
            skip_non_music: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationsSettings {
    pub media_controls: bool,
    pub discord_presence: bool,
    pub discord_show_buttons: bool,
    pub lastfm_enabled: bool,
    pub lastfm_api_key: Option<String>,
    pub lastfm_api_secret: Option<String>,
    pub lastfm_username: Option<String>,
    /// How much of a track has to play before it counts.
    #[serde(default = "half")]
    pub lastfm_percent: u8,
    pub companion_server: bool,
    /// Whether scripts on web pages may ask the companion server too.
    #[serde(default)]
    pub companion_web_pages: bool,
    pub companion_port: u16,
    pub check_for_updates: bool,
    /// Whether a version that was found is put in place, or only told of.
    #[serde(default = "yes")]
    pub install_updates: bool,
    /// Whether the player can send its music to other devices.
    #[serde(default)]
    pub other_devices: bool,
    /// The one that was used last. Finding it again can take a while.
    #[serde(default)]
    pub last_device: Option<CastDevice>,
}

/// A Chromecast, a TV or speaker that works like one, or a group of those.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastDevice {
    /// What it is called for good. Its name and its address may change.
    pub id: String,
    pub name: String,
    pub address: IpAddr,
    /// A group shares its address with one of its speakers and has a port of its own.
    pub port: u16,
}

fn half() -> u8 {
    50
}

fn yes() -> bool {
    true
}

impl Default for IntegrationsSettings {
    fn default() -> Self {
        Self {
            media_controls: true,
            discord_presence: false,
            discord_show_buttons: true,
            lastfm_enabled: false,
            lastfm_api_key: None,
            lastfm_api_secret: None,
            lastfm_username: None,
            lastfm_percent: half(),
            companion_server: false,
            companion_web_pages: false,
            companion_port: 9863,
            check_for_updates: true,
            install_updates: yes(),
            other_devices: false,
            last_device: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HotkeysSettings {
    pub play_pause: Option<String>,
    pub next: Option<String>,
    pub previous: Option<String>,
    pub volume_up: Option<String>,
    pub volume_down: Option<String>,
    pub mute: Option<String>,
    pub like: Option<String>,
    pub dislike: Option<String>,
    #[serde(default)]
    pub shuffle: Option<String>,
    #[serde(default)]
    pub repeat: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub mini_width: f32,
    pub mini_height: f32,
    /// Its upper left corner, where windows know their place.
    #[serde(default)]
    pub mini_at: Option<(f32, f32)>,
    pub mini_always_on_top: bool,
    pub last_video_id: Option<String>,
    pub last_playlist_id: Option<String>,
    pub last_volume: f32,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 1380.0,
            height: 880.0,
            maximized: false,
            mini_width: 320.0,
            mini_height: 320.0,
            mini_at: None,
            mini_always_on_top: true,
            last_video_id: None,
            last_playlist_id: None,
            last_volume: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub identity: Identity,
    pub appearance: AppearanceSettings,
    pub playback: PlaybackSettings,
    pub sound: SoundSettings,
    pub quality: QualitySettings,
    pub downloads: DownloadSettings,
    pub integrations: IntegrationsSettings,
    pub hotkeys: HotkeysSettings,
    pub window: WindowState,
}

// ---------------------------------------------------------------------------
// Listening Stats Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayRecord {
    pub at_ms: i64,
    pub video_id: String,
    pub title: String,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
    pub thumb: Option<String>,
    pub seconds: u32,
    pub is_podcast: bool,
    pub playlist_id: Option<String>,
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StatsRange {
    #[default]
    Week,
    Month,
    Year,
    All,
}

impl StatsRange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "Last 7 days",
            Self::Month => "Last 30 days",
            Self::Year => "Last 12 months",
            Self::All => "All time",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedItem {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub thumb: Option<String>,
    pub plays: u32,
    pub seconds: u64,
    pub video_id: Option<String>,
    pub browse: Option<BrowseTarget>,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarPoint {
    pub key: String,
    pub label: String,
    pub tooltip: String,
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ListeningSummary {
    pub total_seconds: u64,
    pub total_plays: u64,
    pub unique_tracks: usize,
    pub unique_artists: usize,
    pub has_any_plays: bool,
    /// Whether there are any podcasts at all, and how many plays of them are left out here.
    pub has_podcasts: bool,
    #[serde(default)]
    pub hidden_podcasts: u64,
    /// Seconds in the same stretch of time before this one.
    #[serde(default)]
    pub earlier_seconds: u64,
    pub bars: Vec<BarPoint>,
    #[serde(default)]
    pub hour_bars: Vec<BarPoint>,
    pub top_tracks: Vec<RankedItem>,
    pub top_artists: Vec<RankedItem>,
    pub top_albums: Vec<RankedItem>,
}

// ---------------------------------------------------------------------------
// Downloads & Offline Library Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedTrack {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
    pub duration_seconds: u32,
    pub duration_text: String,
    pub file: String,
    pub cover: Option<String>,
    pub size_bytes: u64,
    pub format: String,
    pub bitrate_kbps: Option<u32>,
    pub added_at_ms: i64,
    pub collection_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedCollection {
    pub id: String,
    pub playlist_id: Option<String>,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub cover: Option<String>,
    pub track_ids: Vec<String>,
    pub added_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadJobStatus {
    Queued,
    Downloading,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadJob {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub thumb_url: Option<String>,
    pub collection_id: Option<String>,
    /// Everything that waits for this song: playlists and albums can share it.
    #[serde(default)]
    pub owners: Vec<String>,
    pub status: DownloadJobStatus,
    pub progress: u8,
    pub speed: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    Ready,
    Updating,
    #[default]
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DownloadSnapshot {
    pub tracks: HashMap<String, DownloadedTrack>,
    pub collections: HashMap<String, DownloadedCollection>,
    pub jobs: Vec<DownloadJob>,
    pub paused: bool,
    pub directory: String,
    pub total_bytes: u64,
    pub engine_status: EngineStatus,
    pub engine_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionDownloadState {
    None,
    Downloading,
    Partial,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionDownloadProgress {
    pub total: usize,
    pub done: usize,
    pub percent: u8,
    pub state: CollectionDownloadState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadTrackRequest {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<Link>,
    pub album: Option<Link>,
    pub duration_seconds: u32,
    pub duration_text: String,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadCollectionRequest {
    pub id: String,
    pub playlist_id: Option<String>,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub thumb_url: Option<String>,
    pub tracks: Vec<DownloadTrackRequest>,
}

// ---------------------------------------------------------------------------
// Pins, Routes & Resolved Streams
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedItem {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub thumb: Option<String>,
    pub browse: BrowseTarget,
    pub playlist_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Route {
    #[default]
    Home,
    Explore,
    NewReleases,
    Charts,
    Moods,
    History,
    Library {
        tab: LibraryTab,
    },
    Search {
        query: String,
        params: Option<String>,
    },
    Browse {
        target: BrowseTarget,
    },
    Listening,
    Downloads {
        collection_id: Option<String>,
    },
    Settings {
        tab: SettingsTab,
    },
}

impl Route {
    /// The home page, also with one of its chips on.
    pub fn is_home(&self) -> bool {
        match self {
            Self::Home => true,
            Self::Browse { target } => target.id == "FEmusic_home",
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LibraryTab {
    #[default]
    Playlists,
    Songs,
    Albums,
    Artists,
    Podcasts,
}

impl LibraryTab {
    pub const ALL: [Self; 5] = [
        Self::Playlists,
        Self::Songs,
        Self::Albums,
        Self::Artists,
        Self::Podcasts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Playlists => "Playlists",
            Self::Songs => "Songs",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
            Self::Podcasts => "Podcasts",
        }
    }

    pub fn browse_id(self) -> &'static str {
        match self {
            Self::Playlists => "FEmusic_liked_playlists",
            Self::Songs => "FEmusic_liked_videos",
            Self::Albums => "FEmusic_liked_albums",
            Self::Artists => "FEmusic_library_corpus_track_artists",
            Self::Podcasts => "FEmusic_library_non_music_audio_list",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarLibraryTab {
    #[default]
    Playlists,
    Albums,
    Artists,
}

impl SidebarLibraryTab {
    pub const ALL: [Self; 3] = [Self::Playlists, Self::Albums, Self::Artists];

    pub fn label(self) -> &'static str {
        match self {
            Self::Playlists => "Playlists",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
        }
    }

    pub fn browse_id(self) -> &'static str {
        match self {
            Self::Playlists => "FEmusic_liked_playlists",
            Self::Albums => "FEmusic_liked_albums",
            Self::Artists => "FEmusic_library_corpus_track_artists",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SettingsTab {
    #[default]
    General,
    Look,
    Playback,
    Downloads,
    Integrations,
    Shortcuts,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Look,
        Self::Playback,
        Self::Downloads,
        Self::Integrations,
        Self::Shortcuts,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Look => "Look",
            Self::Playback => "Playback",
            Self::Downloads => "Downloads",
            Self::Integrations => "Integrations",
            Self::Shortcuts => "Shortcuts",
            Self::About => "About",
        }
    }
}

/// One of the sizes that a video comes in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSize {
    /// What it is called by, such as 1080. A wide or tall video has another height.
    pub lines: u32,
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedStream {
    pub audio_url: String,
    /// The sizes that its video comes in, from the best down.
    #[serde(default)]
    pub video_sizes: Vec<VideoSize>,
    pub mime_type: String,
    pub codec: String,
    pub ext: String,
    pub bitrate_kbps: Option<u32>,
    pub content_length: Option<u64>,
    pub headers: Vec<(String, String)>,
    pub is_local: bool,
    #[serde(default)]
    pub is_live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub name: String,
    pub notes: String,
    pub url: String,
    /// What this system can install, if the release has it.
    #[serde(default)]
    pub package: Option<UpdatePackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePackage {
    pub name: String,
    pub url: String,
    /// Where the release says what its files hash to.
    pub sums_url: String,
}

/// Set of currently active download collection IDs (used to avoid deleting downloading collections).
pub type ActiveCollectionSet = HashSet<String>;

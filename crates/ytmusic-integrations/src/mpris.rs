//! What the media panel of a Linux desktop shows and can do, through MPRIS. Takes the place of `souvlaki`'s
//! own, which knows neither shuffle nor repeat.

use souvlaki::{MediaControlEvent, MediaMetadata, MediaPlayback, MediaPosition, SeekDirection};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ytmusic_core::RepeatMode;
use zbus::blocking::{Connection, connection::Builder};
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, Value};

pub use zbus::Error;

const PLACE: &str = "/org/mpris/MediaPlayer2";
const TRACK: &str = "/io/github/ryanbarlow97/YTMusic/Track";
/// A position that is further off than this is a jump, which panels want to hear about.
const JUMP: Duration = Duration::from_secs(1);

/// What someone did in the panel.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    Control(MediaControlEvent),
    /// `souvlaki` has no word for it.
    Repeat(RepeatMode),
}

type Tell = Box<dyn Fn(Asked) + Send + Sync>;

/// The panel's side of the app. It is gone once this is dropped.
#[derive(Debug)]
pub struct MediaControls {
    desktop: Connection,
}

impl MediaControls {
    pub fn new(
        bus_name: &str,
        app_name: &str,
        tell: impl Fn(Asked) + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let tell: Arc<Tell> = Arc::new(Box::new(tell));
        let app = App {
            name: app_name.to_owned(),
            entry: bus_name.to_owned(),
            tell: Arc::clone(&tell),
        };
        let desktop = Builder::session()?
            .serve_at(PLACE, app)?
            .serve_at(PLACE, Player::new(tell))?
            .name(format!("org.mpris.MediaPlayer2.{bus_name}"))?
            .build()?;
        Ok(Self { desktop })
    }

    pub fn detach(&mut self) -> Result<(), Error> {
        self.desktop.clone().close()
    }

    pub fn set_metadata(&mut self, about: MediaMetadata<'_>) -> Result<(), Error> {
        self.change(|player| {
            player.about = About::from(about);
            vec![Changed::Metadata]
        })
    }

    pub fn set_playback(&mut self, playback: MediaPlayback) -> Result<(), Error> {
        self.change(|player| player.go_on(playback, Instant::now()))
    }

    /// From 0 to 1.
    pub fn set_volume(&mut self, volume: f64) -> Result<(), Error> {
        self.change(|player| {
            let is_new = (player.volume - volume).abs() > 0.005;
            player.volume = volume;
            is_new.then_some(Changed::Volume).into_iter().collect()
        })
    }

    pub fn set_modes(&mut self, shuffle: bool, repeat: RepeatMode) -> Result<(), Error> {
        self.change(|player| {
            let mut changed = Vec::new();
            if std::mem::replace(&mut player.shuffle, shuffle) != shuffle {
                changed.push(Changed::Shuffle);
            }
            if std::mem::replace(&mut player.repeat, repeat) != repeat {
                changed.push(Changed::Repeat);
            }
            changed
        })
    }

    fn change(&self, change: impl FnOnce(&mut Player) -> Vec<Changed>) -> Result<(), Error> {
        let place = self.desktop.object_server().interface::<_, Player>(PLACE)?;
        let changed = change(&mut place.get_mut());
        let player = place.get();
        let to = place.signal_emitter();
        zbus::block_on(async {
            for changed in changed {
                match changed {
                    Changed::Metadata => player.metadata_changed(to).await?,
                    Changed::Playback => player.playback_status_changed(to).await?,
                    Changed::Volume => player.volume_changed(to).await?,
                    Changed::Shuffle => player.shuffle_changed(to).await?,
                    Changed::Repeat => player.loop_status_changed(to).await?,
                    Changed::Place(at) => Player::seeked(to, at).await?,
                }
            }
            Ok(())
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Changed {
    Metadata,
    Playback,
    Volume,
    Shuffle,
    Repeat,
    /// It jumped there, in microseconds.
    Place(i64),
}

struct App {
    name: String,
    entry: String,
    tell: Arc<Tell>,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl App {
    fn raise(&self) {
        (self.tell)(Asked::Control(MediaControlEvent::Raise));
    }

    fn quit(&self) {
        (self.tell)(Asked::Control(MediaControlEvent::Quit));
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        &self.name
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        &self.entry
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

/// What plays, in the words of `souvlaki`.
#[derive(Debug, Default)]
struct About {
    title: Option<String>,
    album: Option<String>,
    artist: Option<String>,
    cover: Option<String>,
    lasts: Option<i64>,
}

impl From<MediaMetadata<'_>> for About {
    fn from(about: MediaMetadata<'_>) -> Self {
        let owned = |words: Option<&str>| words.map(str::to_owned);
        Self {
            title: owned(about.title),
            album: owned(about.album),
            artist: owned(about.artist),
            cover: owned(about.cover_url),
            lasts: about.duration.map(micros),
        }
    }
}

fn micros(time: Duration) -> i64 {
    i64::try_from(time.as_micros()).unwrap_or(i64::MAX)
}

struct Player {
    about: About,
    playback: MediaPlayback,
    /// When the position in it was right.
    since: Instant,
    volume: f64,
    shuffle: bool,
    repeat: RepeatMode,
    tell: Arc<Tell>,
}

impl Player {
    fn new(tell: Arc<Tell>) -> Self {
        Self {
            about: About::default(),
            playback: MediaPlayback::Stopped,
            since: Instant::now(),
            volume: 1.0,
            shuffle: false,
            repeat: RepeatMode::None,
            tell,
        }
    }

    fn ask(&self, event: MediaControlEvent) {
        (self.tell)(Asked::Control(event));
    }

    fn place_at(&self, now: Instant) -> Duration {
        let (at, goes_on) = match &self.playback {
            MediaPlayback::Playing { progress } => (progress, true),
            MediaPlayback::Paused { progress } => (progress, false),
            MediaPlayback::Stopped => return Duration::ZERO,
        };
        let at = at.map_or(Duration::ZERO, |at| at.0);
        if goes_on {
            at + now.saturating_duration_since(self.since)
        } else {
            at
        }
    }

    fn go_on(&mut self, playback: MediaPlayback, now: Instant) -> Vec<Changed> {
        let (status, expected) = (self.status(), self.place_at(now));
        self.playback = playback;
        self.since = now;
        let mut changed = Vec::new();
        if self.status() != status {
            changed.push(Changed::Playback);
        }
        let place = self.place_at(now);
        if place.abs_diff(expected) > JUMP {
            changed.push(Changed::Place(micros(place)));
        }
        changed
    }

    fn status(&self) -> &'static str {
        match self.playback {
            MediaPlayback::Playing { .. } => "Playing",
            MediaPlayback::Paused { .. } => "Paused",
            MediaPlayback::Stopped => "Stopped",
        }
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.ask(MediaControlEvent::Next);
    }

    fn previous(&self) {
        self.ask(MediaControlEvent::Previous);
    }

    fn pause(&self) {
        self.ask(MediaControlEvent::Pause);
    }

    fn play_pause(&self) {
        self.ask(MediaControlEvent::Toggle);
    }

    fn stop(&self) {
        self.ask(MediaControlEvent::Stop);
    }

    fn play(&self) {
        self.ask(MediaControlEvent::Play);
    }

    fn seek(&self, by: i64) {
        let way = if by < 0 {
            SeekDirection::Backward
        } else {
            SeekDirection::Forward
        };
        let by = Duration::from_micros(by.unsigned_abs());
        self.ask(MediaControlEvent::SeekBy(way, by));
    }

    fn set_position(&self, _track: ObjectPath<'_>, to: i64) {
        let Ok(at) = u64::try_from(to) else {
            return;
        };
        if self.about.lasts.is_none_or(|lasts| to <= lasts) {
            let at = MediaPosition(Duration::from_micros(at));
            self.ask(MediaControlEvent::SetPosition(at));
        }
    }

    fn open_uri(&self, _address: String) {}

    #[zbus(signal)]
    async fn seeked(to: &SignalEmitter<'_>, at: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        self.status()
    }

    #[zbus(property)]
    fn loop_status(&self) -> &str {
        match self.repeat {
            RepeatMode::None => "None",
            RepeatMode::One => "Track",
            RepeatMode::All => "Playlist",
        }
    }

    // What someone picks shows at once. The app says what it has made of it a moment later.
    #[zbus(property)]
    fn set_loop_status(&mut self, wanted: &str) -> zbus::fdo::Result<()> {
        self.repeat = match wanted {
            "None" => RepeatMode::None,
            "Track" => RepeatMode::One,
            "Playlist" => RepeatMode::All,
            other => return Err(zbus::fdo::Error::InvalidArgs(other.to_owned())),
        };
        (self.tell)(Asked::Repeat(self.repeat));
        Ok(())
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.shuffle
    }

    #[zbus(property)]
    fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        self.ask(MediaControlEvent::SetShuffle(on));
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<&str, Value<'_>> {
        let about = &self.about;
        let track = ObjectPath::from_static_str_unchecked(TRACK);
        let mut says = HashMap::from([("mpris:trackid", Value::from(track))]);
        if let Some(lasts) = about.lasts {
            says.insert("mpris:length", lasts.into());
        }
        let words = [
            ("mpris:artUrl", &about.cover),
            ("xesam:title", &about.title),
            ("xesam:album", &about.album),
        ];
        for (name, words) in words {
            if let Some(words) = words {
                says.insert(name, words.as_str().into());
            }
        }
        if let Some(artist) = &about.artist {
            says.insert("xesam:artist", vec![artist.as_str()].into());
        }
        says
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.volume
    }

    #[zbus(property)]
    fn set_volume(&mut self, volume: f64) {
        if volume.is_finite() {
            self.volume = volume.clamp(0.0, 1.0);
            self.ask(MediaControlEvent::SetVolume(self.volume));
        }
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        micros(self.place_at(Instant::now()))
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

/// Needs a bus of its own: `dbus-run-session -- cargo test -p ytmusic-integrations -- --ignored desktop`
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use zbus::blocking::{Proxy, proxy};
    use zbus::proxy::CacheProperties;

    #[test]
    #[ignore = "needs a session bus"]
    fn the_desktop_shuffles_and_repeats() {
        let within = Duration::from_secs(5);
        let (tell, asked) = channel();
        let tell = std::sync::Mutex::new(tell);
        let mut controls = MediaControls::new("ytmusic_test", "Test", move |wish| {
            let _ = tell.lock().unwrap().send(wish);
        })
        .expect("a bus");
        let panel = Connection::session().expect("a bus");
        let name = "org.mpris.MediaPlayer2.ytmusic_test";
        let player = Proxy::new(&panel, name, PLACE, "org.mpris.MediaPlayer2.Player");
        let player = player.expect("the player");
        // The other one remembers what it has heard, and may not have heard the latest yet
        let now = proxy::Builder::<Proxy<'_>>::new(&panel)
            .destination(name)
            .and_then(|now| now.path(PLACE))
            .and_then(|now| now.interface("org.mpris.MediaPlayer2.Player"))
            .and_then(|now| now.cache_properties(CacheProperties::No).build())
            .expect("the player");
        let says = |name: &str| now.get_property::<String>(name).expect("a word");
        let mut heard = player.receive_property_changed::<bool>("Shuffle");
        assert_eq!(heard.next().expect("the first").get().ok(), Some(false));

        controls.set_modes(true, RepeatMode::All).expect("modes");
        assert_eq!(heard.next().expect("a change").get().ok(), Some(true));
        assert_eq!(says("LoopStatus"), "Playlist");

        player.set_property("Shuffle", false).expect("off");
        let off = Asked::Control(MediaControlEvent::SetShuffle(false));
        assert_eq!(asked.recv_timeout(within), Ok(off));
        player.set_property("LoopStatus", "Track").expect("one");
        let one = Asked::Repeat(RepeatMode::One);
        assert_eq!(asked.recv_timeout(within), Ok(one));
        assert!(player.set_property("LoopStatus", "Twice").is_err());
        assert_eq!(says("LoopStatus"), "Track");

        let at = |secs| Some(MediaPosition(Duration::from_secs(secs)));
        let mut jumps = player.receive_signal("Seeked").expect("to listen");
        let playing = |progress| MediaPlayback::Playing { progress };
        controls.set_playback(playing(at(60))).expect("to play");
        let jump = jumps.next().expect("a jump");
        assert_eq!(jump.body().deserialize::<i64>().ok(), Some(60_000_000));
        assert_eq!(says("PlaybackStatus"), "Playing");
        std::thread::sleep(Duration::from_millis(50));
        let place: i64 = now.get_property("Position").expect("a place");
        assert!((60_050_000..62_000_000).contains(&place), "{place}");

        controls.detach().expect("to leave");
        assert!(now.get_property::<bool>("Shuffle").is_err());
    }
}

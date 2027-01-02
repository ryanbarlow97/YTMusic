//! Plays on one device, and tells of it as the app's own sound engine does.

use serde_json::{Value, json};
use std::cell::Cell;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, sleep, timeout, timeout_at};
use ytmusic_audio::AudioEvent;
use ytmusic_core::{CastDevice, PlaybackState};

use crate::wire::{Link, Message, dial};

/// Google's own receiver, which anyone may use.
const RECEIVER: &str = "CC1AD845";
const DEVICE: &str = "receiver-0";
const CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const CONTROL: &str = "urn:x-cast:com.google.cast.receiver";
const MEDIA: &str = "urn:x-cast:com.google.cast.media";

const TICK: Duration = Duration::from_millis(100);
const PING_EVERY: Duration = Duration::from_secs(5);
const SILENT_FOR: Duration = Duration::from_secs(12);
/// A TV may have to turn on first.
const START_WITHIN: Duration = Duration::from_secs(20);
/// Someone has to find the remote.
const ALLOW_WITHIN: Duration = Duration::from_secs(60);
const LOAD_WITHIN: Duration = Duration::from_secs(20);
/// How long a device that is gone is looked for.
const LOST_FOR: Duration = Duration::from_secs(20);
const TRY_AGAIN: Duration = Duration::from_secs(1);
/// What the device says of its volume right after a change is about the one before.
const VOLUME_SETTLES: Duration = Duration::from_secs(1);
const HOP: f64 = 5.0;
const GOODBYE_WITHIN: Duration = Duration::from_secs(1);

/// A song, with what the device shows of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Song {
    pub generation: u64,
    pub video_id: String,
    pub url: String,
    pub mime: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover: Option<String>,
    pub autoplay: bool,
    pub start_secs: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Load(Box<Song>),
    Play,
    Pause,
    Stop,
    Seek(f64),
    SetVolume(f32),
    SetMuted(bool),
}

#[derive(Debug, Clone)]
pub enum CastEvent {
    /// It asks on its screen whether this computer may play on it.
    HasToAllow,
    /// It takes songs now.
    Ready,
    Sound(AudioEvent),
    Volume {
        level: f32,
        muted: bool,
    },
    /// Nothing comes after this.
    Gone(Gone),
}

/// Why a device plays no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gone {
    /// It could not be started.
    NoAnswer(String),
    Lost,
    /// Someone stopped it there, or plays something else on it.
    Taken,
}

/// The device stops when this is dropped.
pub struct Player {
    orders: UnboundedSender<Order>,
    seeks: Cell<u64>,
    runs: JoinHandle<()>,
}

impl Player {
    /// Has to be called within a Tokio runtime.
    pub fn start(device: CastDevice) -> (Self, UnboundedReceiver<CastEvent>) {
        Self::with(move || {
            let device = device.clone();
            async move { dial(&device).await }
        })
    }

    fn with<S, C>(
        connect: impl Fn() -> C + Send + Sync + 'static,
    ) -> (Self, UnboundedReceiver<CastEvent>)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
        C: Future<Output = io::Result<S>> + Send,
    {
        let (orders, to_do) = mpsc::unbounded_channel();
        let (tell, events) = mpsc::unbounded_channel();
        let runs = tokio::spawn(async move {
            if let Some(why) = play(connect, to_do, &tell).await {
                tracing::info!("the device plays no more: {why:?}");
                let _ = tell.send(CastEvent::Gone(why));
            }
        });
        let seeks = Cell::new(0);
        (
            Self {
                orders,
                seeks,
                runs,
            },
            events,
        )
    }

    pub fn send(&self, order: Order) {
        if matches!(order, Order::Seek(_)) {
            self.seeks.set(self.seeks.get() + 1);
        }
        let _ = self.orders.send(order);
    }

    /// Counted as the app's own sound engine does.
    pub fn seeks(&self) -> u64 {
        self.seeks.get()
    }

    /// Stops the device, and waits until it knows.
    pub async fn end(self) {
        drop(self.orders);
        let _ = timeout(GOODBYE_WITHIN, self.runs).await;
    }
}

/// Returns why it ended, unless nobody wants it any more.
async fn play<S, C>(
    connect: impl Fn() -> C,
    mut orders: UnboundedReceiver<Order>,
    tell: &UnboundedSender<CastEvent>,
) -> Option<Gone>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
    C: Future<Output = io::Result<S>>,
{
    let begun = async {
        let mut talk = Talk::new(Link::new(connect().await?));
        talk.launch(tell).await.map(|()| talk)
    };
    let mut begun = std::pin::pin!(begun);
    // One that nobody wants any more may be starting already, and can only be stopped after that
    let mut is_wanted = true;
    let begun = loop {
        tokio::select! {
            begun = &mut begun => break begun,
            order = orders.recv(), if is_wanted => is_wanted = order.is_some(),
        }
    };
    let mut talk = match begun {
        Ok(talk) => talk,
        Err(why) => return is_wanted.then(|| Gone::NoAnswer(why.to_string())),
    };
    let _ = tell.send(CastEvent::Ready);
    loop {
        match talk.run(&mut orders, tell).await {
            Ok(why) => return why,
            Err(why) => tracing::info!("the device is lost: {why}"),
        }
        // The song plays on by itself meanwhile
        let back = timeout(LOST_FOR, async {
            loop {
                if let Ok(stream) = connect().await {
                    match talk.go_on(Link::new(stream)).await {
                        Ok(is_there) => return is_there,
                        Err(why) => tracing::info!("the device is lost again: {why}"),
                    }
                }
                sleep(TRY_AGAIN).await;
            }
        });
        match back.await {
            Ok(true) => {}
            Ok(false) => return Some(Gone::Taken),
            Err(_) => return Some(Gone::Lost),
        }
    }
}

/// The song as the device plays it.
struct Playing {
    song: Song,
    /// What the device calls it, once it has taken it.
    session: Option<i64>,
    request: u64,
    asked: Instant,
    /// What came before it was taken.
    waiting: Vec<Order>,
    /// A jump that the device has not answered yet. Until then, what it says of its place is old.
    jump: Option<u64>,
    state: PlaybackState,
    secs: f64,
    /// When it was there.
    at: Instant,
    duration: f64,
}

impl Playing {
    fn position(&self) -> f64 {
        let since = match self.state {
            PlaybackState::Playing => self.at.elapsed().as_secs_f64(),
            _ => 0.0,
        };
        let now = self.secs + since;
        if self.duration > 0.0 {
            now.min(self.duration)
        } else {
            now
        }
    }
}

#[derive(Default)]
struct Volume {
    level: f32,
    muted: bool,
    /// The device leaves its volume to others, so that of the song is changed.
    is_fixed: bool,
    wanted: Option<f32>,
    changed: Option<Instant>,
}

struct Talk<S> {
    link: Link<S>,
    requests: u64,
    /// The receiver that was started, and where it is reached.
    receiver: (String, String),
    playing: Option<Playing>,
    /// A song that was stopped before the device had taken it.
    cancelled: Option<u64>,
    seeks: u64,
    volume: Volume,
    heard: Instant,
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> Talk<S> {
    fn new(link: Link<S>) -> Self {
        Self {
            link,
            requests: 0,
            receiver: Default::default(),
            playing: None,
            cancelled: None,
            seeks: 0,
            volume: Volume::default(),
            heard: Instant::now(),
        }
    }

    async fn ask(&mut self, topic: &str, mut says: Value) -> io::Result<u64> {
        self.requests += 1;
        says["requestId"] = self.requests.into();
        let to = match topic {
            MEDIA => self.receiver.1.as_str(),
            _ => DEVICE,
        };
        self.link.send(to, topic, &says).await?;
        Ok(self.requests)
    }

    async fn greet(&mut self, whom: &str) -> io::Result<()> {
        let hello = json!({ "type": "CONNECT" });
        self.link.send(whom, CONNECTION, &hello).await
    }

    async fn next(&mut self) -> io::Result<Message> {
        loop {
            let message = self.link.heard.recv().await;
            if let Some(message) = self.take(message).await? {
                return Ok(message);
            }
        }
    }

    /// Keeps what only says that the device is there to itself.
    async fn take(&mut self, message: Option<Message>) -> io::Result<Option<Message>> {
        let message = message.ok_or(io::ErrorKind::ConnectionReset)?;
        self.heard = Instant::now();
        if message.topic != HEARTBEAT {
            return Ok(Some(message));
        }
        if message.says["type"] == "PING" {
            let pong = json!({ "type": "PONG" });
            self.link.send(&message.from, HEARTBEAT, &pong).await?;
        }
        Ok(None)
    }

    async fn launch(&mut self, tell: &UnboundedSender<CastEvent>) -> io::Result<()> {
        let mut until = Instant::now() + START_WITHIN;
        self.greet(DEVICE).await?;
        let launch = json!({ "type": "LAUNCH", "appId": RECEIVER });
        self.ask(CONTROL, launch).await?;
        loop {
            let message = timeout_at(until, self.next()).await;
            let message = message.map_err(|_| io::Error::other("it does not answer"))??;
            let says = &message.says;
            if says["status"] == "USER_PENDING_AUTHORIZATION" {
                until = Instant::now() + ALLOW_WITHIN;
                let _ = tell.send(CastEvent::HasToAllow);
            }
            if says["type"] == "LAUNCH_ERROR" {
                let why = says["reason"].as_str().unwrap_or("it does not want to");
                return Err(io::Error::other(why.to_owned()));
            }
            let is_ready = |app: &Value| {
                let topics = app["namespaces"].as_array();
                let has_media =
                    topics.is_some_and(|all| all.iter().any(|one| one["name"] == MEDIA));
                app["appId"] == RECEIVER && has_media
            };
            let Some(ours) = receiver_in(says, is_ready) else {
                continue;
            };
            self.receiver = ours;
            self.volume_is(&says["status"]["volume"]);
            let to = self.receiver.1.clone();
            return self.greet(&to).await;
        }
    }

    /// Takes up again what was lost. False if the receiver is not there any more.
    async fn go_on(&mut self, link: Link<S>) -> io::Result<bool> {
        self.link = link;
        self.greet(DEVICE).await?;
        self.ask(CONTROL, json!({ "type": "GET_STATUS" })).await?;
        let session = self.receiver.0.clone();
        loop {
            let message = self.next().await?;
            if message.says["type"] != "RECEIVER_STATUS" {
                continue;
            }
            let ours = receiver_in(&message.says, |app| app["sessionId"] == session.as_str());
            let Some((_, to)) = ours else {
                return Ok(false);
            };
            self.greet(&to).await?;
            let asked = self.ask(MEDIA, json!({ "type": "GET_STATUS" })).await?;
            // The answer to the song itself is lost
            self.cancelled = self.cancelled.map(|_| asked);
            return Ok(true);
        }
    }

    /// Until the connection is lost, or for good.
    async fn run(
        &mut self,
        orders: &mut UnboundedReceiver<Order>,
        tell: &UnboundedSender<CastEvent>,
    ) -> io::Result<Option<Gone>> {
        self.tell_volume(tell);
        let mut ticks = tokio::time::interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut pinged = Instant::now();
        loop {
            tokio::select! {
                order = orders.recv() => match order {
                    Some(order) => {
                        self.seeks += u64::from(matches!(order, Order::Seek(_)));
                        self.obey(order, tell).await?;
                    }
                    None => {
                        let session = self.receiver.0.clone();
                        let stop = json!({ "type": "STOP", "sessionId": session });
                        self.ask(CONTROL, stop).await?;
                        return Ok(None);
                    }
                },
                message = self.link.heard.recv() => {
                    if let Some(message) = self.take(message).await?
                        && let Some(why) = self.listen(&message, tell).await?
                    {
                        return Ok(Some(why));
                    }
                }
                _ = ticks.tick() => {
                    if self.heard.elapsed() > SILENT_FOR {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    if pinged.elapsed() > PING_EVERY {
                        pinged = Instant::now();
                        let ping = json!({ "type": "PING" });
                        self.link.send(DEVICE, HEARTBEAT, &ping).await?;
                        // Its volume may have changed while ours was settling
                        self.ask(CONTROL, json!({ "type": "GET_STATUS" })).await?;
                        // It only speaks up about changes, and its clock is the one that counts
                        if self.playing.as_ref().is_some_and(|now| now.session.is_some()) {
                            self.ask(MEDIA, json!({ "type": "GET_STATUS" })).await?;
                        }
                    }
                    self.tick(tell).await?;
                }
            }
        }
    }

    async fn tick(&mut self, tell: &UnboundedSender<CastEvent>) -> io::Result<()> {
        if let Some(level) = self.volume.wanted.take() {
            self.volume.level = level;
            self.volume.changed = Some(Instant::now());
            self.send_volume(json!({ "level": level })).await?;
        }
        let Some(playing) = &self.playing else {
            return Ok(());
        };
        if playing.session.is_none() && playing.asked.elapsed() > LOAD_WITHIN {
            self.fail("the device does not load it", tell);
        } else if playing.state == PlaybackState::Playing {
            let _ = tell.send(CastEvent::Sound(progress(playing, self.seeks)));
        }
        Ok(())
    }

    async fn obey(&mut self, order: Order, tell: &UnboundedSender<CastEvent>) -> io::Result<()> {
        match order {
            Order::Load(song) => return self.load(*song, tell).await,
            Order::SetVolume(level) => {
                self.volume.wanted = Some(level.clamp(0.0, 1.0));
                return Ok(());
            }
            Order::SetMuted(muted) => {
                self.volume.muted = muted;
                self.volume.changed = Some(Instant::now());
                return self.send_volume(json!({ "muted": muted })).await;
            }
            Order::Stop => {
                let Some(playing) = self.playing.take() else {
                    return Ok(());
                };
                let Some(session) = playing.session else {
                    self.cancelled = Some(playing.request);
                    return Ok(());
                };
                return self.stop(session).await;
            }
            Order::Play | Order::Pause | Order::Seek(_) => {}
        }
        let Some(playing) = self.playing.as_mut() else {
            return Ok(());
        };
        let Some(session) = playing.session else {
            playing.waiting.push(order);
            return Ok(());
        };
        let kind = match order {
            Order::Seek(secs) => {
                (playing.secs, playing.at) = (secs, Instant::now());
                return self.jump(session, secs).await;
            }
            Order::Pause => "PAUSE",
            _ => "PLAY",
        };
        let says = json!({ "type": kind, "mediaSessionId": session });
        self.ask(MEDIA, says).await.map(|_| ())
    }

    async fn stop(&mut self, session: i64) -> io::Result<()> {
        let stop = json!({ "type": "STOP", "mediaSessionId": session });
        self.ask(MEDIA, stop).await.map(|_| ())
    }

    async fn jump(&mut self, session: i64, secs: f64) -> io::Result<()> {
        let says = json!({ "type": "SEEK", "mediaSessionId": session, "currentTime": secs });
        let jump = self.ask(MEDIA, says).await?;
        if let Some(playing) = self.playing.as_mut() {
            playing.jump = Some(jump);
        }
        Ok(())
    }

    async fn load(&mut self, song: Song, tell: &UnboundedSender<CastEvent>) -> io::Result<()> {
        let mut about = json!({
            "metadataType": 3,
            "title": song.title,
            "artist": song.artist,
        });
        if let Some(album) = &song.album {
            about["albumName"] = album.as_str().into();
        }
        if let Some(cover) = &song.cover {
            about["images"] = json!([{ "url": cover }]);
        }
        let load = json!({
            "type": "LOAD",
            "sessionId": self.receiver.0,
            "autoplay": song.autoplay,
            "currentTime": song.start_secs,
            "media": {
                "contentId": song.url,
                "contentType": song.mime,
                "streamType": "BUFFERED",
                "metadata": about,
            },
        });
        let request = self.ask(MEDIA, load).await?;
        let mut playing = Playing {
            session: None,
            request,
            asked: Instant::now(),
            waiting: Vec::new(),
            jump: None,
            state: PlaybackState::Stopped,
            secs: song.start_secs,
            at: Instant::now(),
            duration: 0.0,
            song,
        };
        change(&mut playing, PlaybackState::Loading, tell);
        self.playing = Some(playing);
        // This one replaces it
        self.cancelled = None;
        Ok(())
    }

    async fn send_volume(&mut self, volume: Value) -> io::Result<()> {
        if !self.volume.is_fixed {
            let says = json!({ "type": "SET_VOLUME", "volume": volume });
            return self.ask(CONTROL, says).await.map(|_| ());
        }
        let session = self.playing.as_ref().and_then(|playing| playing.session);
        if let Some(session) = session {
            let says = json!({ "type": "SET_VOLUME", "mediaSessionId": session, "volume": volume });
            self.ask(MEDIA, says).await?;
        }
        Ok(())
    }

    /// Whether it is another than before.
    fn volume_is(&mut self, says: &Value) -> bool {
        let Some(level) = says["level"].as_f64() else {
            return false;
        };
        let was_fixed =
            std::mem::replace(&mut self.volume.is_fixed, says["controlType"] == "fixed");
        if self.volume.is_fixed {
            if !was_fixed {
                (self.volume.level, self.volume.muted) = (1.0, false);
            }
            return !was_fixed;
        }
        let now = (level as f32, says["muted"] == true);
        let settles = self.volume.changed;
        if now == (self.volume.level, self.volume.muted)
            || settles.is_some_and(|at| at.elapsed() < VOLUME_SETTLES)
        {
            return false;
        }
        (self.volume.level, self.volume.muted) = now;
        true
    }

    fn tell_volume(&self, tell: &UnboundedSender<CastEvent>) {
        let _ = tell.send(CastEvent::Volume {
            level: self.volume.level,
            muted: self.volume.muted,
        });
    }

    fn fail(&mut self, why: &str, tell: &UnboundedSender<CastEvent>) {
        if let Some(playing) = self.playing.take() {
            let _ = tell.send(CastEvent::Sound(AudioEvent::Error {
                generation: playing.song.generation,
                message: why.to_owned(),
            }));
        }
    }

    async fn listen(
        &mut self,
        message: &Message,
        tell: &UnboundedSender<CastEvent>,
    ) -> io::Result<Option<Gone>> {
        let says = &message.says;
        let request = says["requestId"].as_u64().unwrap_or(0);
        let is_load = |playing: &Playing| playing.session.is_none() && playing.request == request;
        match says["type"].as_str().unwrap_or_default() {
            "CLOSE" if message.from == self.receiver.1 => return Ok(Some(Gone::Taken)),
            "RECEIVER_STATUS" => {
                let session = self.receiver.0.as_str();
                if receiver_in(says, |app| app["sessionId"] == session).is_none() {
                    return Ok(Some(Gone::Taken));
                }
                if self.volume_is(&says["status"]["volume"]) {
                    self.tell_volume(tell);
                }
            }
            "MEDIA_STATUS" => {
                let songs = says["status"].as_array().map_or(&[][..], Vec::as_slice);
                let taken = songs
                    .first()
                    .and_then(|song| song["mediaSessionId"].as_i64());
                if let Some(session) = taken
                    && self.cancelled.take_if(|song| *song == request).is_some()
                {
                    self.stop(session).await?;
                }
                let Some(playing) = self.playing.as_mut() else {
                    return Ok(None);
                };
                if playing.session.is_none() {
                    if playing.request != request || taken.is_none() {
                        return Ok(None);
                    }
                    playing.session = taken;
                    let waiting = std::mem::take(&mut playing.waiting);
                    if self.volume.is_fixed {
                        let volume =
                            json!({ "level": self.volume.level, "muted": self.volume.muted });
                        self.send_volume(volume).await?;
                    }
                    for order in waiting {
                        Box::pin(self.obey(order, tell)).await?;
                    }
                }
                return self.follow(songs, request, tell).await;
            }
            "LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST" | "INVALID_PLAYER_STATE"
                if self.playing.as_ref().is_some_and(is_load) =>
            {
                let code = &says["detailedErrorCode"];
                self.fail(&format!("the device does not take it ({code})"), tell);
            }
            _ => {}
        }
        Ok(None)
    }

    /// What the device says about the songs that it has.
    async fn follow(
        &mut self,
        songs: &[Value],
        request: u64,
        tell: &UnboundedSender<CastEvent>,
    ) -> io::Result<Option<Gone>> {
        let Some((playing, session)) = self.playing.as_mut().and_then(|playing| {
            let session = playing.session?;
            Some((playing, session))
        }) else {
            return Ok(None);
        };
        let ours = |song: &&Value| song["mediaSessionId"] == session;
        let Some(now) = songs.iter().find(ours) else {
            // Only an answer to what was asked since counts
            if request <= playing.request {
                return Ok(None);
            }
            if !songs.is_empty() {
                return Ok(Some(Gone::Taken));
            }
            // It ended while nobody listened
            self.end(tell);
            return Ok(None);
        };
        if let Some(duration) = now["media"]["duration"].as_f64() {
            playing.duration = duration.max(0.0);
        }
        playing.jump = playing.jump.filter(|jump| request < *jump);
        let secs = now["currentTime"]
            .as_f64()
            .filter(|_| playing.jump.is_none());
        (playing.secs, playing.at) = (secs.unwrap_or_else(|| playing.position()), Instant::now());
        let state = match now["playerState"].as_str().unwrap_or_default() {
            "PLAYING" => PlaybackState::Playing,
            "PAUSED" => PlaybackState::Paused,
            "BUFFERING" => PlaybackState::Buffering,
            _ => match now["idleReason"].as_str().unwrap_or_default() {
                "FINISHED" => {
                    self.end(tell);
                    return Ok(None);
                }
                "ERROR" => {
                    self.fail("the device cannot play it", tell);
                    return Ok(None);
                }
                "CANCELLED" | "INTERRUPTED" => return Ok(Some(Gone::Taken)),
                _ => PlaybackState::Loading,
            },
        };
        let has_paused = state == PlaybackState::Paused && playing.state == PlaybackState::Playing;
        let secs = playing.secs;
        change(playing, state, tell);
        let _ = tell.send(CastEvent::Sound(progress(playing, self.seeks)));
        // A Google TV goes on in silence for some seconds, which are missing later. Jumping back to the very
        // place does nothing, so it goes elsewhere first
        if has_paused {
            let elsewhere = if secs > HOP { secs - HOP } else { secs + HOP };
            self.jump(session, elsewhere).await?;
            self.jump(session, secs).await?;
        }
        Ok(None)
    }

    fn end(&mut self, tell: &UnboundedSender<CastEvent>) {
        if let Some(playing) = self.playing.take() {
            let _ = tell.send(CastEvent::Sound(AudioEvent::TrackEnded {
                generation: playing.song.generation,
                video_id: playing.song.video_id,
            }));
        }
    }
}

/// The session and the address of the receiver that `is_it`.
fn receiver_in(says: &Value, is_it: impl Fn(&Value) -> bool) -> Option<(String, String)> {
    let apps = says["status"]["applications"].as_array()?;
    let app = apps.iter().find(|app| is_it(app))?;
    let text = |key: &str| Some(app[key].as_str()?.to_owned());
    Some((text("sessionId")?, text("transportId")?))
}

fn change(playing: &mut Playing, state: PlaybackState, tell: &UnboundedSender<CastEvent>) {
    if playing.state != state {
        playing.state = state;
        let generation = playing.song.generation;
        let _ = tell.send(CastEvent::Sound(AudioEvent::StateChanged {
            generation,
            state,
        }));
    }
}

fn progress(playing: &Playing, seeks: u64) -> AudioEvent {
    AudioEvent::Progress {
        generation: playing.song.generation,
        seeks,
        position_secs: playing.position(),
        duration_secs: playing.duration,
        is_live: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{packed, receive};
    use tokio::io::{AsyncWriteExt, DuplexStream};

    /// A device that does as it is told by the test.
    struct Pretend {
        player: Option<Player>,
        events: UnboundedReceiver<CastEvent>,
        calls: mpsc::UnboundedReceiver<DuplexStream>,
        stream: DuplexStream,
    }

    impl Pretend {
        /// With the receiver running.
        async fn new(volume: Value) -> Self {
            let mut device = Self::asked().await;
            device.runs(volume).await;
            assert!(matches!(device.event().await, CastEvent::Ready));
            device
        }

        /// When it has been asked for the receiver.
        async fn asked() -> Self {
            let (call, calls) = mpsc::unbounded_channel();
            let (player, events) = Player::with(move || {
                let call = call.clone();
                async move {
                    let (ours, theirs) = tokio::io::duplex(1 << 16);
                    call.send(theirs).map_err(io::Error::other)?;
                    Ok(ours)
                }
            });
            let mut device = Self {
                player: Some(player),
                events,
                calls,
                stream: tokio::io::duplex(1).0,
            };
            device.stream = device.calls.recv().await.unwrap();
            device.is_asked("LAUNCH").await;
            device
        }

        fn order(&self, order: Order) {
            self.player.as_ref().unwrap().send(order);
        }

        /// The next thing that it has to do, besides showing that it is there.
        async fn is_asked(&mut self, what: &str) -> Value {
            loop {
                let message = receive(&mut self.stream).await.unwrap().unwrap();
                let says = message.says;
                if says["type"] == what {
                    return says;
                }
                let quiet = ["CONNECT", "PING", "GET_STATUS"];
                assert!(
                    quiet.contains(&says["type"].as_str().unwrap()),
                    "{says} came before {what}"
                );
            }
        }

        async fn say(&mut self, topic: &str, says: Value) {
            let bytes = packed("tv", "*", topic, &says);
            self.stream.write_all(&bytes).await.unwrap();
        }

        async fn runs(&mut self, volume: Value) {
            let app = json!({
                "appId": RECEIVER, "sessionId": "s", "transportId": "tv", "namespaces": [{ "name": MEDIA }],
            });
            let status = json!({ "applications": [app], "volume": volume });
            self.say(
                CONTROL,
                json!({ "type": "RECEIVER_STATUS", "status": status }),
            )
            .await;
        }

        async fn plays(&mut self, request: &Value, status: Value) {
            let says = json!({ "type": "MEDIA_STATUS", "requestId": request, "status": [status] });
            self.say(MEDIA, says).await;
        }

        /// Puts a song on and lets it play from `secs`.
        async fn takes(&mut self, generation: u64, secs: f64) -> Value {
            self.order(Order::Load(Box::new(Song {
                generation,
                ..song()
            })));
            let load = self.is_asked("LOAD").await;
            let media = json!({ "duration": 200.0 });
            let status = json!({
                "mediaSessionId": generation, "playerState": "PLAYING", "currentTime": secs, "media": media,
            });
            self.plays(&load["requestId"], status).await;
            assert_eq!(self.state().await, (generation, PlaybackState::Loading));
            assert_eq!(self.state().await, (generation, PlaybackState::Playing));
            load
        }

        async fn event(&mut self) -> CastEvent {
            self.events.recv().await.expect("it goes on")
        }

        async fn state(&mut self) -> (u64, PlaybackState) {
            loop {
                if let CastEvent::Sound(AudioEvent::StateChanged { generation, state }) =
                    self.event().await
                {
                    return (generation, state);
                }
            }
        }

        /// What comes, besides the position and the volume.
        async fn news(&mut self) -> CastEvent {
            loop {
                let event = self.event().await;
                let is_small = matches!(
                    event,
                    CastEvent::Volume { .. } | CastEvent::Sound(AudioEvent::Progress { .. })
                );
                if !is_small {
                    return event;
                }
            }
        }

        async fn position(&mut self) -> f64 {
            loop {
                if let CastEvent::Sound(AudioEvent::Progress { position_secs, .. }) =
                    self.event().await
                {
                    return position_secs;
                }
            }
        }
    }

    fn song() -> Song {
        Song {
            video_id: "id".to_owned(),
            url: "https://example.com/song".to_owned(),
            autoplay: true,
            ..Song::default()
        }
    }

    fn own() -> Value {
        json!({ "controlType": "master", "level": 0.5, "muted": false })
    }

    #[tokio::test(start_paused = true)]
    async fn a_song_plays_to_its_end_and_its_position_moves_on() {
        let mut device = Pretend::new(own()).await;
        device.takes(1, 10.0).await;
        assert_eq!(device.position().await, 10.0);
        sleep(Duration::from_secs(3)).await;
        let mut secs = 0.0;
        while secs < 12.9 {
            secs = device.position().await;
            assert!(secs < 13.2, "{secs}");
        }
        let over = json!({ "mediaSessionId": 1, "playerState": "IDLE", "idleReason": "FINISHED" });
        device.plays(&json!(0), over).await;
        let news = device.news().await;
        assert!(matches!(
            news,
            CastEvent::Sound(AudioEvent::TrackEnded { generation: 1, .. })
        ));
        // The next one replaces it, and what comes late of the one before changes nothing
        device.order(Order::Load(Box::new(Song {
            generation: 2,
            ..song()
        })));
        let load = device.is_asked("LOAD").await;
        let late =
            json!({ "mediaSessionId": 1, "playerState": "IDLE", "idleReason": "INTERRUPTED" });
        device.plays(&json!(0), late).await;
        device
            .plays(
                &load["requestId"],
                json!({ "mediaSessionId": 2, "playerState": "PLAYING" }),
            )
            .await;
        assert_eq!(device.state().await, (2, PlaybackState::Loading));
        assert_eq!(device.state().await, (2, PlaybackState::Playing));
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_keeps_its_place() {
        let mut device = Pretend::new(own()).await;
        device.takes(1, 10.0).await;
        // With the remote of the TV
        let paused = json!({ "mediaSessionId": 1, "playerState": "PAUSED", "currentTime": 12.5 });
        device.plays(&json!(0), paused.clone()).await;
        assert_eq!(device.state().await, (1, PlaybackState::Paused));
        for secs in [7.5, 12.5] {
            let asked = device.is_asked("SEEK").await;
            assert_eq!(asked["currentTime"], secs);
            let now = json!({ "mediaSessionId": 1, "playerState": "PAUSED", "currentTime": secs });
            device.plays(&asked["requestId"], now).await;
            // Nobody sees that it went elsewhere
            assert_eq!(device.position().await, 12.5);
        }
        assert_eq!(device.position().await, 12.5);
        // Someone jumps with the remote
        let jumped = json!({ "mediaSessionId": 1, "playerState": "PAUSED", "currentTime": 90.0 });
        device.plays(&json!(0), jumped).await;
        assert_eq!(device.position().await, 90.0);
        device.order(Order::Play);
        device.is_asked("PLAY").await;
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_wanted_while_a_song_loads_is_done_after() {
        let mut device = Pretend::new(own()).await;
        device.order(Order::Load(Box::new(song())));
        device.order(Order::Pause);
        let load = device.is_asked("LOAD").await;
        assert_eq!(load["media"]["streamType"], "BUFFERED");
        device
            .plays(
                &load["requestId"],
                json!({ "mediaSessionId": 7, "playerState": "BUFFERING" }),
            )
            .await;
        assert_eq!(device.is_asked("PAUSE").await["mediaSessionId"], 7);
    }

    #[tokio::test(start_paused = true)]
    async fn a_song_that_is_stopped_while_it_loads_does_not_play() {
        let mut device = Pretend::new(own()).await;
        device.order(Order::Load(Box::new(song())));
        device.order(Order::Stop);
        let load = device.is_asked("LOAD").await;
        sleep(TICK).await;
        device
            .plays(
                &load["requestId"],
                json!({ "mediaSessionId": 7, "playerState": "BUFFERING" }),
            )
            .await;
        assert_eq!(device.is_asked("STOP").await["mediaSessionId"], 7);
    }

    #[tokio::test(start_paused = true)]
    async fn a_song_that_cannot_be_played_is_an_error() {
        let mut device = Pretend::new(own()).await;
        device.order(Order::Load(Box::new(song())));
        let load = device.is_asked("LOAD").await;
        device
            .say(
                MEDIA,
                json!({ "type": "LOAD_FAILED", "requestId": load["requestId"] }),
            )
            .await;
        assert!(matches!(
            device.news().await,
            CastEvent::Sound(AudioEvent::StateChanged { .. })
        ));
        assert!(matches!(
            device.news().await,
            CastEvent::Sound(AudioEvent::Error { .. })
        ));
        // One that says nothing at all
        device.order(Order::Load(Box::new(song())));
        device.is_asked("LOAD").await;
        let started = Instant::now();
        loop {
            device.say(HEARTBEAT, json!({ "type": "PING" })).await;
            let news = timeout(Duration::from_secs(4), device.news()).await;
            if matches!(news, Ok(CastEvent::Sound(AudioEvent::Error { .. }))) {
                break;
            }
            assert!(started.elapsed() < LOAD_WITHIN + PING_EVERY);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn someone_else_may_take_the_device() {
        let others = [
            (
                MEDIA,
                json!({ "type": "MEDIA_STATUS", "status": [{
                "mediaSessionId": 1, "playerState": "IDLE", "idleReason": "CANCELLED",
            }] }),
            ),
            (
                CONTROL,
                json!({ "type": "RECEIVER_STATUS", "status": { "applications": [{
                "appId": "other", "sessionId": "o", "transportId": "o",
            }] } }),
            ),
            (CONNECTION, json!({ "type": "CLOSE" })),
        ];
        for (topic, says) in others {
            let mut device = Pretend::new(own()).await;
            device.takes(1, 0.0).await;
            device.say(topic, says).await;
            assert!(matches!(device.news().await, CastEvent::Gone(Gone::Taken)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_device_is_found_again_or_given_up() {
        let mut device = Pretend::new(own()).await;
        device.takes(1, 30.0).await;
        // Silent, as without a network
        device.stream = device.calls.recv().await.unwrap();
        device.runs(own()).await;
        device.is_asked("GET_STATUS").await;
        let on = json!({ "mediaSessionId": 1, "playerState": "PLAYING", "currentTime": 50.0 });
        device.plays(&json!(0), on).await;
        while device.position().await < 50.0 {}
        // The song ended meanwhile
        device.stream = device.calls.recv().await.unwrap();
        device.runs(own()).await;
        device.is_asked("GET_STATUS").await;
        let asked = device.is_asked("GET_STATUS").await;
        let nothing =
            json!({ "type": "MEDIA_STATUS", "requestId": asked["requestId"], "status": [] });
        device.say(MEDIA, nothing).await;
        assert!(matches!(
            device.news().await,
            CastEvent::Sound(AudioEvent::TrackEnded { .. })
        ));
        let started = Instant::now();
        assert!(matches!(device.news().await, CastEvent::Gone(Gone::Lost)));
        assert!(started.elapsed() < SILENT_FOR + LOST_FOR + PING_EVERY);
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_missed_is_asked_for() {
        let mut device = Pretend::new(own()).await;
        device.takes(1, 30.0).await;
        // Right after a change here, one over there looks like an old answer
        device.order(Order::SetVolume(0.3));
        device.is_asked("SET_VOLUME").await;
        for _ in 0..2 {
            device.runs(json!({ "level": 0.8 })).await;
            device.is_asked("GET_STATUS").await;
        }
        loop {
            if let CastEvent::Volume { level, .. } = device.event().await
                && level == 0.8
            {
                break;
            }
        }
        // Someone else put a song on
        let asked = device.is_asked("GET_STATUS").await;
        let other = json!({ "mediaSessionId": 9, "playerState": "PLAYING" });
        device.plays(&asked["requestId"], other).await;
        assert!(matches!(device.news().await, CastEvent::Gone(Gone::Taken)));
    }

    #[tokio::test(start_paused = true)]
    async fn volume_goes_to_the_device_or_else_to_the_song() {
        let mut device = Pretend::new(own()).await;
        device.order(Order::SetVolume(0.2));
        device.order(Order::SetVolume(0.3));
        let asked = device.is_asked("SET_VOLUME").await;
        assert_eq!(asked["volume"]["level"], json!(0.3_f32));
        assert!(asked.get("mediaSessionId").is_none());

        let fixed = json!({ "controlType": "fixed", "level": 1.0 });
        let mut device = Pretend::new(fixed).await;
        device.order(Order::SetVolume(0.3));
        sleep(TICK * 2).await;
        device.order(Order::Load(Box::new(song())));
        let load = device.is_asked("LOAD").await;
        device
            .plays(
                &load["requestId"],
                json!({ "mediaSessionId": 4, "playerState": "BUFFERING" }),
            )
            .await;
        let asked = device.is_asked("SET_VOLUME").await;
        assert_eq!(asked["volume"]["level"], json!(0.3_f32));
        assert_eq!(asked["mediaSessionId"], 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tv_may_ask_first() {
        let asks = json!({ "type": "LAUNCH_STATUS", "status": "USER_PENDING_AUTHORIZATION" });
        let mut device = Pretend::asked().await;
        device.say(CONTROL, asks.clone()).await;
        assert!(matches!(device.event().await, CastEvent::HasToAllow));
        sleep(START_WITHIN * 2).await;
        device.runs(own()).await;
        assert!(matches!(device.event().await, CastEvent::Ready));

        let mut device = Pretend::asked().await;
        device.say(CONTROL, asks).await;
        assert!(matches!(device.event().await, CastEvent::HasToAllow));
        // The listener does not want to wait
        device.player.take().unwrap().end().await;
        device.runs(own()).await;
        assert_eq!(device.is_asked("STOP").await["sessionId"], "s");

        let mut device = Pretend::asked().await;
        assert!(matches!(
            device.event().await,
            CastEvent::Gone(Gone::NoAnswer(_))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn the_device_stops_when_nobody_wants_it_any_more() {
        let mut device = Pretend::new(own()).await;
        let end = tokio::spawn(device.player.take().unwrap().end());
        assert_eq!(device.is_asked("STOP").await["sessionId"], "s");
        end.await.unwrap();
        assert!(device.calls.recv().await.is_none());
    }
}

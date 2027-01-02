//! Music videos.
//!
//! `ffmpeg` reads the stream of a video and hands over its pictures as they are, at the speed they were made
//! for. They wait on the shelf of a [`VideoScreen`], from which the window takes the one that belongs to what
//! is heard each time it draws. So nothing else has to happen for a new picture, and the window sets the pace.

use std::collections::VecDeque;
use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use crate::types::{AudioEvent, VideoSource, VideoTrouble};

/// Larger pictures than this are made smaller.
const WIDEST: u32 = 3840;
const FASTEST: u32 = 60;
/// What the pictures that wait may take up, and how many there are at least and at most.
const SHELF_BYTES: usize = 96 << 20;
const SHELF_PICTURES: (usize, usize) = (4, 10);
/// A picture may be shown this much before its time, which is less than any screen would tell apart.
const EARLY_SECS: f64 = 0.004;
/// Pictures that are later than this are left out, unless nothing else has come for a while.
const LATE_SECS: f64 = 0.1;
const LONGEST_STILL: Duration = Duration::from_millis(250);
/// This far behind it is quicker to start again at the right place.
const LOST_SECS: f64 = 4.0;
/// Without anyone looking for this long, or paused for this long, `ffmpeg` is let go of until it is needed.
const UNWATCHED: Duration = Duration::from_secs(2);
const PAUSED: Duration = Duration::from_secs(60);
/// A stream that breaks after this many pictures was fine until then.
const LASTING: u64 = 240;
/// The sharp size gets this long to catch up with the small one.
const CATCHING_UP: Duration = Duration::from_secs(12);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// The time that pictures go by
// ---------------------------------------------------------------------------

/// Where the song is, as told by the `AudioEngine`.
///
/// The engine knows it from how much sound has left its buffer, which happens in lumps. For pictures it runs
/// evenly between those, and is brought in line little by little.
pub(crate) struct PlaybackClock {
    position_bits: AtomicU64,
    pace: Mutex<Pace>,
}

#[derive(Clone, Copy)]
struct Pace {
    secs: f64,
    at: Instant,
    playing: bool,
    speed: f64,
}

impl Pace {
    /// A difference larger than this is a jump.
    const JUMP_SECS: f64 = 0.2;
    const PULL: f64 = 0.05;

    fn secs_at(&self, now: Instant) -> f64 {
        if self.playing {
            self.secs + now.saturating_duration_since(self.at).as_secs_f64() * self.speed
        } else {
            self.secs
        }
    }

    fn told(&mut self, secs: f64, now: Instant) {
        let own = self.secs_at(now);
        let off = secs - own;
        self.secs = if !self.playing || off.abs() > Self::JUMP_SECS {
            secs
        } else {
            own + off * Self::PULL
        };
        self.at = now;
    }

    fn carry_on(&mut self, now: Instant) {
        self.secs = self.secs_at(now);
        self.at = now;
    }
}

impl PlaybackClock {
    pub(crate) fn new() -> Self {
        Self {
            position_bits: AtomicU64::new(0.0_f64.to_bits()),
            pace: Mutex::new(Pace {
                secs: 0.0,
                at: Instant::now(),
                playing: false,
                speed: 1.0,
            }),
        }
    }

    pub(crate) fn set_position(&self, secs: f64) {
        let secs = secs.max(0.0);
        self.position_bits.store(secs.to_bits(), Ordering::Relaxed);
        lock(&self.pace).told(secs, Instant::now());
    }

    pub(crate) fn position(&self) -> f64 {
        f64::from_bits(self.position_bits.load(Ordering::Relaxed))
    }

    /// The position for pictures.
    fn even_position(&self) -> f64 {
        lock(&self.pace).secs_at(Instant::now())
    }

    pub(crate) fn set_playing(&self, playing: bool) {
        let mut pace = lock(&self.pace);
        pace.carry_on(Instant::now());
        pace.playing = playing;
    }

    fn is_playing(&self) -> bool {
        lock(&self.pace).playing
    }

    pub(crate) fn set_speed(&self, speed: f32) {
        let mut pace = lock(&self.pace);
        pace.carry_on(Instant::now());
        pace.speed = f64::from(speed.clamp(0.25, 4.0));
    }

    fn speed(&self) -> f64 {
        lock(&self.pace).speed
    }
}

// ---------------------------------------------------------------------------
// Where the pictures are
// ---------------------------------------------------------------------------

/// One picture of a video, with its light and its colours apart and the colours at half the size.
#[derive(Debug)]
pub struct Picture {
    /// No two pictures have the same one.
    pub number: u64,
    pub width: u32,
    pub height: u32,
    pub at_secs: f64,
    /// Whether black is 0 and white is 255. In most videos they are 16 and 235.
    pub full_range: bool,
    /// The light, then the blue, then the red.
    pub planes: Vec<u8>,
}

impl Picture {
    pub fn colour_size(&self) -> (u32, u32) {
        (self.width.div_ceil(2), self.height.div_ceil(2))
    }
}

fn picture_bytes(width: u32, height: u32) -> usize {
    let colour = width.div_ceil(2) as usize * height.div_ceil(2) as usize;
    width as usize * height as usize + colour * 2
}

/// What the window shows of a video. Every copy shows the same.
#[derive(Clone)]
pub struct VideoScreen(Arc<Screen>);

struct Screen {
    clock: Arc<PlaybackClock>,
    shelf: Mutex<Shelf>,
    room: Condvar,
}

struct Shelf {
    /// Whose pictures are taken. Those with a later turn may take over, and earlier ones are done.
    turn: u64,
    last_turn: u64,
    pictures: u64,
    waiting: VecDeque<Arc<Picture>>,
    showing: Option<Arc<Picture>>,
    looked: Instant,
    spare: Vec<Vec<u8>>,
    /// How many pictures were shown, and how many had no turn as the window came too late for them.
    shown: u64,
    passed: u64,
}

impl Shelf {
    /// Ends all turns so far.
    fn next_turn(&mut self) -> u64 {
        self.turn = self.last_turn + 1;
        self.last_turn = self.turn;
        self.waiting.clear();
        self.turn
    }

    fn show(&mut self, picture: Arc<Picture>) {
        if let Some(before) = self.showing.replace(picture)
            && let Ok(before) = Arc::try_unwrap(before)
            && self.spare.len() < 2
        {
            self.spare.push(before.planes);
        }
    }
}

impl fmt::Debug for VideoScreen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoScreen").finish_non_exhaustive()
    }
}

impl VideoScreen {
    pub(crate) fn new(clock: Arc<PlaybackClock>) -> Self {
        Self(Arc::new(Screen {
            clock,
            shelf: Mutex::new(Shelf {
                turn: 0,
                last_turn: 0,
                pictures: 0,
                waiting: VecDeque::new(),
                showing: None,
                looked: Instant::now(),
                spare: Vec::new(),
                shown: 0,
                passed: 0,
            }),
            room: Condvar::new(),
        }))
    }

    /// A screen with one picture that stays, given as light, blue and red.
    pub fn still(width: u32, height: u32, planes: Vec<u8>) -> Self {
        let screen = Self::new(Arc::new(PlaybackClock::new()));
        assert_eq!(planes.len(), picture_bytes(width, height));
        lock(&screen.0.shelf).showing = Some(Arc::new(Picture {
            number: 0,
            width,
            height,
            at_secs: 0.0,
            full_range: false,
            planes,
        }));
        screen
    }

    /// The picture that belongs to what is heard now.
    pub fn picture(&self) -> Option<Arc<Picture>> {
        let now = self.0.clock.even_position() + EARLY_SECS;
        let mut shelf = lock(&self.0.shelf);
        shelf.looked = Instant::now();
        let before = shelf.waiting.len();
        while shelf
            .waiting
            .front()
            .is_some_and(|next| next.at_secs <= now)
        {
            let Some(next) = shelf.waiting.pop_front() else {
                break;
            };
            shelf.show(next);
        }
        let taken = (before - shelf.waiting.len()) as u64;
        if taken > 0 {
            shelf.shown += 1;
            shelf.passed += taken - 1;
            self.0.room.notify_all();
        }
        shelf.showing.clone()
    }

    /// Width over height of the picture that shows. Asking for it is not looking.
    pub fn shape(&self) -> Option<f32> {
        let shelf = lock(&self.0.shelf);
        let showing = shelf.showing.as_ref()?;
        Some(showing.width as f32 / showing.height as f32)
    }

    /// How long the picture stays that [`Self::picture`] would give now. Nothing while the song is paused.
    pub fn stays_for(&self) -> Option<Duration> {
        const NOTHING_YET: Duration = Duration::from_millis(30);
        if !self.0.clock.is_playing() {
            return None;
        }
        let now = self.0.clock.even_position();
        let next = lock(&self.0.shelf)
            .waiting
            .iter()
            .map(|picture| picture.at_secs - now)
            .find(|left| *left > EARLY_SECS);
        Some(next.map_or(NOTHING_YET, |left| {
            Duration::from_secs_f64((left / self.0.clock.speed()).clamp(0.0, 1.0))
        }))
    }

    /// Takes everything off, for a song that has nothing to do with it.
    pub(crate) fn clear(&self) {
        let mut shelf = lock(&self.0.shelf);
        shelf.next_turn();
        if shelf.shown > 0 {
            let (shown, passed) = (shelf.shown, shelf.passed);
            tracing::debug!(shown, passed, "the video is over");
        }
        (shelf.shown, shelf.passed) = (0, 0);
        shelf.showing = None;
        shelf.spare.clear();
    }

    /// Gives the shelf to a new decoder. The picture stays until that has one.
    fn hand_over(&self) -> u64 {
        lock(&self.0.shelf).next_turn()
    }
}

// ---------------------------------------------------------------------------
// Where the pictures come from
// ---------------------------------------------------------------------------

/// Puts the pictures of a video on a [`VideoScreen`] for as long as it is kept.
pub(crate) struct VideoDecoder {
    stopped: Arc<AtomicBool>,
    children: Arc<Children>,
}

/// The `ffmpeg` of the video and the one of its small size.
type Children = [Mutex<Option<Child>>; 2];
const MAIN: usize = 0;
const QUICK: usize = 1;

impl VideoDecoder {
    /// Starts where the song is.
    pub(crate) fn spawn(
        generation: u64,
        source: VideoSource,
        duration_secs: f64,
        screen: VideoScreen,
        events: broadcast::Sender<AudioEvent>,
    ) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let children = Arc::new(Children::default());
        let reader = Reader {
            generation,
            source,
            duration_secs,
            turn: screen.hand_over(),
            screen,
            events,
            stopped: Arc::clone(&stopped),
            children: Arc::clone(&children),
            place: MAIN,
        };
        in_the_background(move || reader.run());
        Self { stopped, children }
    }
}

fn in_the_background(work: impl FnOnce() + Send + 'static) {
    let thread = thread::Builder::new().name("ytmusic-video".into());
    if let Err(error) = thread.spawn(work) {
        tracing::warn!("no thread for the video: {error}");
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // Its pictures end with it, and so does the thread that waits for them
        for child in &*self.children {
            if let Some(child) = lock(child).as_mut() {
                let _ = child.kill();
            }
        }
    }
}

/// How `ffmpeg` is asked. What it does not know is left out the next time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Way {
    /// Reads in blocks over one connection, so that a jump does not need a new one.
    blocks: bool,
    /// Has the graphics card do the work, which pays off for large pictures.
    graphics: bool,
}

impl Way {
    fn first(tall: bool) -> Self {
        Self {
            blocks: !NO_BLOCKS.load(Ordering::Relaxed),
            graphics: tall,
        }
    }

    fn plainer(self) -> Option<Self> {
        if self.blocks {
            Some(Self {
                blocks: false,
                ..self
            })
        } else {
            self.graphics.then_some(Self {
                graphics: false,
                ..self
            })
        }
    }
}

/// Versions of `ffmpeg` before 8 do not know the blocks.
static NO_BLOCKS: AtomicBool = AtomicBool::new(false);

enum End {
    Stopped,
    Finished,
    /// Nobody needs it for now.
    Resting,
    Lost,
    Broken {
        pictures: u64,
        reason: String,
    },
    Missing,
    TooSlow,
}

/// The first line of what `ffmpeg` gives, such as `YUV4MPEG2 W1920 H1080 F25:1 Ip A1:1 C420mpeg2`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Format {
    width: u32,
    height: u32,
    picture_secs: f64,
    full_range: bool,
}

impl Format {
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.trim_end().split(' ');
        if parts.next() != Some("YUV4MPEG2") {
            return None;
        }
        let (mut width, mut height, mut picture_secs, mut full_range) = (0, 0, 0.0, false);
        for part in parts {
            let Some(kind) = part.chars().next() else {
                continue;
            };
            let value = &part[kind.len_utf8()..];
            match kind {
                'W' => width = value.parse().ok()?,
                'H' => height = value.parse().ok()?,
                'F' => {
                    let (pictures, secs) = value.split_once(':')?;
                    picture_secs = secs.parse::<f64>().ok()? / pictures.parse::<f64>().ok()?;
                }
                'X' => full_range |= value == "COLORRANGE=FULL",
                _ => {}
            }
        }
        let sensible = (1..=8192).contains(&width)
            && (1..=8192).contains(&height)
            && picture_secs.is_finite()
            && picture_secs > 0.0;
        sensible.then_some(Self {
            width,
            height,
            picture_secs,
            full_range,
        })
    }
}

struct Reader {
    generation: u64,
    source: VideoSource,
    duration_secs: f64,
    turn: u64,
    screen: VideoScreen,
    events: broadcast::Sender<AudioEvent>,
    stopped: Arc<AtomicBool>,
    children: Arc<Children>,
    place: usize,
}

impl Reader {
    fn run(mut self) {
        const TRIES: u32 = 3;
        let mut way = Way::first(self.source.tall);
        let mut tries = 0;
        loop {
            if !self.start_quick() {
                return;
            }
            let end = self.play(way);
            self.let_go();
            match end {
                End::Stopped | End::Finished => return,
                End::Lost => {}
                End::Resting => {
                    if !self.wait_until_needed() {
                        return;
                    }
                }
                End::Missing => return self.give_up(VideoTrouble::NoFfmpeg),
                End::TooSlow => return self.give_up(VideoTrouble::TooSlow),
                End::Broken { pictures, reason } => {
                    tracing::debug!(pictures, ?way, "the video stopped: {reason}");
                    // An address that is no longer good stays that way
                    if is_refused(&reason) {
                        return self.give_up(VideoTrouble::Stream(reason));
                    }
                    if pictures == 0
                        && let Some(plainer) = way.plainer()
                    {
                        if way.blocks && reason.contains("Option") {
                            NO_BLOCKS.store(true, Ordering::Relaxed);
                        }
                        way = plainer;
                        continue;
                    }
                    if pictures > LASTING {
                        tries = 0;
                    }
                    tries += 1;
                    if tries >= TRIES {
                        return self.give_up(VideoTrouble::Stream(reason));
                    }
                    way = Way::first(self.source.tall);
                    thread::sleep(Duration::from_millis(200) * tries);
                }
            }
            if self.is_stopped() {
                return;
            }
        }
    }

    /// Has the small size go first, and takes the turn after it.
    fn start_quick(&mut self) -> bool {
        let mut shelf = lock(&self.screen.0.shelf);
        if self.turn < shelf.turn || self.is_stopped() {
            return false;
        }
        let Some(url) = self.source.quick.clone() else {
            return true;
        };
        let turn = shelf.next_turn();
        shelf.last_turn += 1;
        self.turn = shelf.last_turn;
        drop(shelf);

        let quick = Self {
            source: VideoSource {
                url,
                tall: false,
                quick: None,
                headers: self.source.headers.clone(),
            },
            turn,
            screen: self.screen.clone(),
            events: self.events.clone(),
            stopped: Arc::clone(&self.stopped),
            children: Arc::clone(&self.children),
            place: QUICK,
            generation: self.generation,
            duration_secs: self.duration_secs,
        };
        in_the_background(move || {
            // What goes wrong with it is of no matter, as the other one is on its way
            quick.play(Way::first(false));
            quick.let_go();
        });
        true
    }

    fn child(&self) -> MutexGuard<'_, Option<Child>> {
        lock(&self.children[self.place])
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn tell(&self, event: AudioEvent) {
        let _ = self.events.send(event);
    }

    fn give_up(&self, trouble: VideoTrouble) {
        if !self.is_stopped() {
            self.tell(AudioEvent::VideoLost {
                generation: self.generation,
                trouble,
            });
        }
    }

    fn let_go(&self) {
        if let Some(mut child) = self.child().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn command(&self, way: Way, from_secs: f64) -> Command {
        let mut command = Command::new("ffmpeg");
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        if way.graphics {
            command.args(["-hwaccel", "auto"]);
        }
        if self.source.url.starts_with("http") {
            command.args(["-rw_timeout", "10000000", "-reconnect", "1"]);
            command.args(["-reconnect_streamed", "1", "-reconnect_delay_max", "3"]);
            if way.blocks {
                command.args(["-multiple_requests", "1", "-request_size", "1000000"]);
            }
            if let Some(headers) = format_headers(&self.source.headers) {
                command.arg("-headers").arg(headers);
            }
        }
        if from_secs > 0.05 {
            command.arg("-ss").arg(format!("{from_secs:.3}"));
        }
        command.arg("-i").arg(&self.source.url);
        command.args(["-map", "0:v:0", "-fpsmax", &FASTEST.to_string()]);
        command.arg("-vf");
        command.arg(format!("scale=w='min({WIDEST},iw)':h=-1"));
        command.args(["-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe", "-"]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    }

    fn play(&self, way: Way) -> End {
        let clock = &self.screen.0.clock;
        let from_secs = clock.even_position();
        let started = Instant::now();
        let mut child = match self.command(way, from_secs).spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return End::Missing,
            Err(error) => {
                return End::Broken {
                    pictures: 0,
                    reason: error.to_string(),
                };
            }
        };
        let (Some(pictures), Some(mut complaints)) = (child.stdout.take(), child.stderr.take())
        else {
            return End::Stopped;
        };
        *self.child() = Some(child);
        // It may have been stopped before there was anything to stop
        if self.is_stopped() {
            return End::Stopped;
        }
        let complaints = thread::spawn(move || {
            let mut said = Vec::new();
            let _ = complaints.read_to_end(&mut said);
            String::from_utf8_lossy(&said).trim().to_owned()
        });

        let mut shown = 0;
        let end = self.take_pictures(BufReader::new(pictures), from_secs, started, &mut shown);
        if let Some(end) = end {
            return end;
        }
        if self.is_stopped() {
            return End::Stopped;
        }
        let fine = self.ended_well();
        let near_the_end =
            self.duration_secs <= 0.0 || clock.even_position() > self.duration_secs - 3.0;
        // A video can be shorter than its song, so one that ended well is taken at its word
        if shown > 0 && (fine || near_the_end) {
            return End::Finished;
        }
        End::Broken {
            pictures: shown,
            reason: complaints
                .join()
                .ok()
                .filter(|said| !said.is_empty())
                .unwrap_or_else(|| "it ended without a word".to_owned()),
        }
    }

    /// Without its pictures `ffmpeg` has nothing left to do, so it is not given long.
    fn ended_well(&self) -> bool {
        for _ in 0..100 {
            let status = self.child().as_mut().map(Child::try_wait);
            match status {
                Some(Ok(Some(status))) => return status.success(),
                Some(Ok(None)) => thread::sleep(Duration::from_millis(10)),
                _ => return false,
            }
        }
        self.let_go();
        false
    }

    /// Reads until there is nothing more, which is no end by itself.
    fn take_pictures(
        &self,
        mut pictures: BufReader<ChildStdout>,
        from_secs: f64,
        started: Instant,
        shown: &mut u64,
    ) -> Option<End> {
        let clock = &self.screen.0.clock;
        let mut line = String::new();
        pictures.read_line(&mut line).ok()?;
        let format = Format::parse(&line)?;
        let bytes = picture_bytes(format.width, format.height);
        let places = (SHELF_BYTES / bytes).clamp(SHELF_PICTURES.0, SHELF_PICTURES.1);
        let began = Instant::now();
        let mut last = Instant::now();
        let mut spare = None;

        for count in 0_u64.. {
            // Each picture has a line of its own
            line.clear();
            if pictures.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let mut planes = spare
                .take()
                .or_else(|| lock(&self.screen.0.shelf).spare.pop())
                .filter(|planes: &Vec<u8>| planes.len() == bytes)
                .unwrap_or_else(|| vec![0; bytes]);
            pictures.read_exact(&mut planes).ok()?;
            if self.is_stopped() {
                return Some(End::Stopped);
            }

            let at_secs = from_secs + count as f64 * format.picture_secs;
            let late = clock.even_position() - at_secs;
            if self.is_waiting_for(late) {
                if began.elapsed() > CATCHING_UP {
                    return Some(End::TooSlow);
                }
                spare = Some(planes);
                continue;
            }
            if count > 0 && late > LATE_SECS && clock.is_playing() {
                if late > LOST_SECS && began.elapsed().as_secs_f64() > LOST_SECS {
                    return Some(End::Lost);
                }
                if last.elapsed() < LONGEST_STILL {
                    spare = Some(planes);
                    continue;
                }
            }
            let picture = Picture {
                number: 0,
                width: format.width,
                height: format.height,
                at_secs,
                full_range: format.full_range,
                planes,
            };
            if let Err(end) = self.put(picture, places, *shown == 0) {
                return Some(end);
            }
            last = Instant::now();
            *shown += 1;
            if *shown == 1 {
                tracing::debug!(
                    height = format.height,
                    after_ms = started.elapsed().as_millis() as u64,
                    left_out = count,
                    "the video has a picture"
                );
            }
        }
        None
    }

    /// Whether another one shows its pictures until this one has caught up.
    fn is_waiting_for(&self, late: f64) -> bool {
        let shelf = lock(&self.screen.0.shelf);
        self.turn > shelf.turn
            && shelf.showing.is_some()
            && late > 0.0
            && self.screen.0.clock.is_playing()
    }

    /// Waits for a place on the shelf. The first picture is shown at once, unless it is early.
    fn put(&self, mut picture: Picture, places: usize, first: bool) -> Result<(), End> {
        let Screen { clock, shelf, room } = &*self.screen.0;
        let mut shelf = lock(shelf);
        let began = Instant::now();
        while !first && shelf.waiting.len() >= places {
            if self.is_stopped() || self.turn < shelf.turn {
                return Err(End::Stopped);
            }
            let unwatched = shelf.looked.elapsed().min(began.elapsed());
            if unwatched
                > if clock.is_playing() {
                    UNWATCHED
                } else {
                    PAUSED
                }
            {
                return Err(End::Resting);
            }
            shelf = room
                .wait_timeout(shelf, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if self.turn < shelf.turn {
            return Err(End::Stopped);
        }
        shelf.pictures += 1;
        picture.number = shelf.pictures;
        let picture = Arc::new(picture);
        let takes_over = self.turn > shelf.turn;
        shelf.turn = self.turn;
        if takes_over {
            // Those of the other one that come before it are still good
            let from = picture.at_secs;
            shelf.waiting.retain(|other| other.at_secs < from);
        }
        if first && takes_over && picture.at_secs > clock.even_position() {
            shelf.waiting.push_back(picture);
        } else if first {
            shelf.waiting.clear();
            shelf.show(picture);
            drop(shelf);
            self.tell(AudioEvent::VideoReady {
                generation: self.generation,
            });
        } else {
            shelf.waiting.push_back(picture);
        }
        Ok(())
    }

    /// Whether anyone came back for it.
    fn wait_until_needed(&self) -> bool {
        let Screen { clock, shelf, .. } = &*self.screen.0;
        loop {
            if self.is_stopped() {
                return false;
            }
            if clock.is_playing() && lock(shelf).looked.elapsed() < Duration::from_millis(500) {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn is_refused(reason: &str) -> bool {
    ["HTTP error 4", "Server returned 4", "403 Forbidden"]
        .iter()
        .any(|sign| reason.contains(sign))
}

fn format_headers(headers: &[(String, String)]) -> Option<String> {
    let breaks = |text: &str| text.contains(['\r', '\n']);
    let lines: String = headers
        .iter()
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, value)| !name.is_empty() && !breaks(name) && !breaks(value))
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    (!lines.is_empty()).then_some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(at_secs: f64) -> Picture {
        Picture {
            number: 0,
            width: 2,
            height: 2,
            at_secs,
            full_range: false,
            planes: vec![0; 6],
        }
    }

    fn reader(screen: &VideoScreen) -> (Reader, broadcast::Receiver<AudioEvent>) {
        let (events, heard) = broadcast::channel(8);
        let reader = Reader {
            generation: 1,
            source: VideoSource::default(),
            duration_secs: 100.0,
            turn: screen.hand_over(),
            screen: screen.clone(),
            events,
            stopped: Arc::default(),
            children: Arc::default(),
            place: MAIN,
        };
        (reader, heard)
    }

    #[test]
    fn the_first_line_tells_size_speed_and_range() {
        let format = Format::parse(
            "YUV4MPEG2 W1920 H1080 F24000:1001 Ip A1:1 C420mpeg2 XYSCSS=420MPEG2 XCOLORRANGE=LIMITED\n",
        )
        .expect("a format");
        assert_eq!((format.width, format.height), (1920, 1080));
        assert!((format.picture_secs - 1001.0 / 24000.0).abs() < 1e-9);
        assert!(!format.full_range);
        assert!(
            Format::parse("YUV4MPEG2 W4 H4 F25:1 XCOLORRANGE=FULL").is_some_and(|f| f.full_range)
        );
        assert_eq!(Format::parse("YUV4MPEG2 W0 H1080 F25:1"), None);
        assert_eq!(Format::parse("YUV4MPEG2 W10 H10 F0:0"), None);
        assert_eq!(Format::parse("something else"), None);
    }

    #[test]
    fn odd_sizes_keep_all_of_their_colour() {
        assert_eq!(picture_bytes(1920, 1080), 1920 * 1080 * 3 / 2);
        assert_eq!(picture_bytes(5, 3), 15 + 2 * 3 * 2);
    }

    #[test]
    fn the_clock_runs_evenly_between_lumps_and_follows_jumps() {
        let start = Instant::now();
        let mut pace = Pace {
            secs: 10.0,
            at: start,
            playing: true,
            speed: 1.0,
        };
        // Told every 10 ms, but only moving every 40
        let mut before = 10.0;
        for step in 1..400_u64 {
            let now = start + Duration::from_millis(step * 10);
            pace.told(10.0 + (step / 4) as f64 * 0.04, now);
            let secs = pace.secs_at(now);
            assert!((0.005..0.015).contains(&(secs - before)), "step {step}");
            before = secs;
        }
        assert!((before - 13.98).abs() < 0.04);

        let now = start + Duration::from_secs(4);
        pace.told(90.0, now);
        assert_eq!(pace.secs_at(now), 90.0);
        pace.carry_on(now);
        pace.playing = false;
        assert_eq!(pace.secs_at(now + Duration::from_secs(9)), 90.0);
    }

    #[test]
    fn a_screen_shows_what_belongs_to_the_song() {
        let clock = Arc::new(PlaybackClock::new());
        let screen = VideoScreen::new(Arc::clone(&clock));
        let (reader, mut heard) = reader(&screen);
        assert!(screen.picture().is_none());

        for count in 0..5 {
            let put = reader.put(picture(f64::from(count)), 10, count == 0);
            assert!(put.is_ok());
        }
        assert!(matches!(
            heard.try_recv(),
            Ok(AudioEvent::VideoReady { generation: 1 })
        ));
        assert_eq!(screen.picture().map(|p| p.at_secs), Some(0.0));
        assert_eq!(screen.stays_for(), None);

        clock.set_position(2.5);
        assert_eq!(screen.picture().map(|p| p.at_secs), Some(2.0));
        clock.set_playing(true);
        let left = screen.stays_for().expect("the next one").as_secs_f64();
        assert!((0.4..=0.5).contains(&left), "{left}");

        // Another one takes over: the picture stays, and the old one can put nothing there
        screen.hand_over();
        assert_eq!(screen.picture().map(|p| p.at_secs), Some(2.0));
        assert!(matches!(
            reader.put(picture(6.0), 10, false),
            Err(End::Stopped)
        ));
        screen.clear();
        assert!(screen.picture().is_none());
    }

    #[test]
    fn the_sharp_one_takes_over_without_a_gap() {
        let clock = Arc::new(PlaybackClock::new());
        let screen = VideoScreen::new(Arc::clone(&clock));
        let (quick, _heard) = reader(&screen);
        let sharp = Reader {
            turn: {
                let mut shelf = lock(&screen.0.shelf);
                shelf.last_turn += 1;
                shelf.last_turn
            },
            events: quick.events.clone(),
            source: VideoSource::default(),
            screen: screen.clone(),
            stopped: Arc::default(),
            children: Arc::default(),
            ..quick
        };
        for count in 0..4 {
            assert!(quick.put(picture(f64::from(count)), 10, count == 0).is_ok());
        }
        clock.set_position(1.2);
        clock.set_playing(true);
        assert!(sharp.is_waiting_for(0.4) && !sharp.is_waiting_for(-0.1));
        assert!(!quick.is_waiting_for(0.4));

        // Its first one that is in time goes behind what comes before that
        assert!(sharp.put(picture(2.0), 10, true).is_ok());
        let times = |screen: &VideoScreen| -> Vec<f64> {
            let shelf = lock(&screen.0.shelf);
            shelf
                .waiting
                .iter()
                .map(|picture| picture.at_secs)
                .collect()
        };
        assert_eq!(times(&screen), [1.0, 2.0]);
        assert!(matches!(
            quick.put(picture(4.0), 10, false),
            Err(End::Stopped)
        ));
        assert!(sharp.put(picture(3.0), 10, false).is_ok());
        assert_eq!(times(&screen), [1.0, 2.0, 3.0]);
        assert_eq!(screen.picture().map(|p| p.at_secs), Some(1.0));
    }

    #[test]
    fn what_ffmpeg_does_not_know_is_left_out() {
        let mut way = Way {
            blocks: true,
            graphics: true,
        };
        let mut ways = vec![way];
        while let Some(plainer) = way.plainer() {
            way = plainer;
            ways.push(way);
        }
        let plain: Vec<_> = ways.iter().map(|way| (way.blocks, way.graphics)).collect();
        assert_eq!(plain, [(true, true), (false, true), (false, false)]);
    }

    /// Runs `ffmpeg` on a video it makes itself, where there is one.
    #[test]
    fn pictures_come_at_their_own_speed() {
        let file = std::env::temp_dir().join(format!("ytmusic-video-{}.mkv", std::process::id()));
        let made = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi"])
            .args(["-i", "testsrc=size=320x240:rate=50:duration=4"])
            .args(["-c:v", "mpeg4", "-g", "25"])
            .arg(&file)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }
        let clock = Arc::new(PlaybackClock::new());
        clock.set_position(1.0);
        let screen = VideoScreen::new(Arc::clone(&clock));
        let (events, mut heard) = broadcast::channel(8);
        let source = VideoSource {
            url: file.to_string_lossy().into_owned(),
            ..VideoSource::default()
        };
        let decoder = VideoDecoder::spawn(7, source, 4.0, screen.clone(), events);
        let ready = heard.blocking_recv();
        assert!(matches!(
            ready,
            Ok(AudioEvent::VideoReady { generation: 7 })
        ));

        clock.set_playing(true);
        let (mut seen, mut last) = (0, 0);
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(1) {
            if let Some(picture) = screen.picture()
                && picture.number != last
            {
                last = picture.number;
                seen += 1;
                let off = picture.at_secs - clock.even_position();
                assert!(seen < 5 || off.abs() < 0.1, "{off} s off");
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!((40..=52).contains(&seen), "{seen} pictures in a second");
        drop(decoder);
        let _ = std::fs::remove_file(file);
    }
}

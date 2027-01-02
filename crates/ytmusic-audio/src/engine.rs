use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use symphonia_core::errors::{Error as SymphoniaError, SeekErrorKind};
use symphonia_core::formats::well_known::FORMAT_ID_MKV;
use symphonia_core::formats::{SeekMode, SeekTo, SeekedTo};
use symphonia_core::units::{Time, Timestamp};
use tokio::sync::broadcast;
use ytmusic_core::PlaybackState;

use crate::dsp::{AudioDsp, StereoHermiteResampler};
use crate::fade::{Fade, fade_from_here};
use crate::source::{AudioError, OpenedTrack, StreamWatch, is_hls, open_audio_source};
use crate::types::{AudioCommand, AudioEvent, AudioSource, LoopBounds, NextSong, VideoSource};
use crate::video::{PlaybackClock, VideoDecoder, VideoScreen};

/// Power-of-two ring buffer sample capacity (131072 samples = 65536 stereo frames ~= 1.36 s @ 48 kHz).
const RING_CAPACITY: usize = 131_072;
const RING_MASK: usize = RING_CAPACITY - 1;

/// Producer fill target (~341 ms @ 48 kHz) eliminating PipeWire/ALSA burst & frame-spike underruns
/// while Seek/Pause/Stop remain instantaneous via immediate ring flush.
const TARGET_BUFFER_SAMPLES: usize = 32_768;

/// Progress event cadence while playing (~15 Hz).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(66);

/// Spectrum FFT emission cadence while playing & active (~30 Hz).
const SPECTRUM_INTERVAL: Duration = Duration::from_millis(33);

/// How often to look for a sound card while there is none.
const OUTPUT_RETRY: Duration = Duration::from_secs(2);

/// Broadcast channel capacity for engine events.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Lock-free, wait-free SPSC stereo `f32` ring buffer with zero allocations in the audio callback.
struct AudioRingBuffer {
    buf: Box<[AtomicU32]>,
    read_pos: AtomicUsize,
    write_pos: AtomicUsize,
    playing: AtomicBool,
    /// Every speaker plays, and not only the two in front.
    fills: AtomicBool,
}

impl AudioRingBuffer {
    fn new() -> Self {
        let mut storage = Vec::with_capacity(RING_CAPACITY);
        for _ in 0..RING_CAPACITY {
            storage.push(AtomicU32::new(0.0_f32.to_bits()));
        }
        Self {
            buf: storage.into_boxed_slice(),
            read_pos: AtomicUsize::new(0),
            write_pos: AtomicUsize::new(0),
            playing: AtomicBool::new(false),
            fills: AtomicBool::new(false),
        }
    }

    #[inline]
    fn set_playing(&self, playing: bool) {
        self.playing.store(playing, Ordering::Release);
    }

    #[inline]
    fn len(&self) -> usize {
        let r = self.read_pos.load(Ordering::Acquire);
        let w = self.write_pos.load(Ordering::Acquire);
        w.wrapping_sub(r)
    }

    #[inline]
    fn available_write(&self) -> usize {
        (RING_CAPACITY - 2).saturating_sub(self.len())
    }

    /// Producer-only: pushes interleaved stereo `f32` samples (always even count) into the ring.
    fn push_slice(&self, samples: &[f32]) -> usize {
        let max_even = (self.available_write() / 2) * 2;
        let to_write = ((samples.len() / 2) * 2).min(max_even);
        if to_write == 0 {
            return 0;
        }
        let w = self.write_pos.load(Ordering::Acquire);
        for (i, &s) in samples[..to_write].iter().enumerate() {
            self.buf[(w.wrapping_add(i)) & RING_MASK].store(s.to_bits(), Ordering::Relaxed);
        }
        self.write_pos
            .store(w.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    /// How many samples are still to be played before the one that was written at `mark`.
    fn left_until(&self, mark: usize) -> usize {
        let left = mark.wrapping_sub(self.read_pos.load(Ordering::Acquire));
        usize::try_from(left.cast_signed()).unwrap_or(0)
    }

    /// Producer-only: atomically discards all buffered samples (used on seek/stop/load).
    fn flush(&self) {
        let w = self.write_pos.load(Ordering::Acquire);
        self.read_pos.store(w, Ordering::Release);
    }

    /// Consumer-only (real-time `cpal` callback): reads stereo frames into any `cpal` sample format
    /// and channel count with zero allocations and zero locks.
    fn pop_into_output<T>(&self, output: &mut [T], device_channels: usize)
    where
        T: Sample + FromSample<f32>,
    {
        if !self.playing.load(Ordering::Acquire) {
            output.fill(T::EQUILIBRIUM);
            return;
        }

        let ch = device_channels.max(1);
        let fills = self.fills.load(Ordering::Relaxed);
        let total_frames = output.len() / ch;
        let r = self.read_pos.load(Ordering::Acquire);
        let w = self.write_pos.load(Ordering::Acquire);
        let avail_frames = w.wrapping_sub(r) / 2;
        let frames_to_read = total_frames.min(avail_frames);

        for frame_idx in 0..frames_to_read {
            let base = r.wrapping_add(frame_idx * 2);
            let l = f32::from_bits(self.buf[base & RING_MASK].load(Ordering::Relaxed));
            let rv =
                f32::from_bits(self.buf[base.wrapping_add(1) & RING_MASK].load(Ordering::Relaxed));
            let out_base = frame_idx * ch;
            if ch == 2 {
                output[out_base] = T::from_sample(l);
                output[out_base + 1] = T::from_sample(rv);
            } else if ch == 1 {
                output[out_base] = T::from_sample(0.5 * (l + rv));
            } else {
                let frame = &mut output[out_base..out_base + ch];
                for (speaker, sample) in frame.iter_mut().enumerate() {
                    *sample = match share_of(speaker, ch, fills) {
                        Some((left, right)) => T::from_sample(left * l + right * rv),
                        None => T::EQUILIBRIUM,
                    };
                }
            }
        }

        for sample in &mut output[frames_to_read * ch..] {
            *sample = T::EQUILIBRIUM;
        }

        // Advance read_pos only if producer did not concurrently flush it.
        if frames_to_read > 0
            && self
                .read_pos
                .compare_exchange(
                    r,
                    r.wrapping_add(frames_to_read * 2),
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_err()
        {
            // A concurrent seek/load flushed the buffer mid-callback; emit silence to avoid glitch.
            output.fill(T::EQUILIBRIUM);
        }
    }

    /// Consumer-only (headless software clock fallback): drains `frames` stereo frames.
    fn drain_frames(&self, frames: usize) -> usize {
        if frames == 0 || !self.playing.load(Ordering::Acquire) {
            return 0;
        }
        let r = self.read_pos.load(Ordering::Acquire);
        let w = self.write_pos.load(Ordering::Acquire);
        let avail_frames = w.wrapping_sub(r) / 2;
        let to_drain = frames.min(avail_frames);
        if to_drain > 0
            && self
                .read_pos
                .compare_exchange(
                    r,
                    r.wrapping_add(to_drain * 2),
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_ok()
        {
            to_drain
        } else {
            0
        }
    }
}

/// How much of left and right a speaker plays, in the order that Windows, macOS and most others have them:
/// front, center, subwoofer, and then pairs behind and beside.
fn share_of(speaker: usize, speakers: usize, fills: bool) -> Option<(f32, f32)> {
    match (speaker, speakers) {
        (0, _) => Some((1.0, 0.0)),
        (1, _) => Some((0.0, 1.0)),
        _ if !fills => None,
        // Four speakers are two pairs
        (_, 4) => share_of(speaker % 2, speakers, fills),
        // The center, and with six and more the subwoofer
        (2, _) | (3, 6..) => Some((0.5, 0.5)),
        // One behind, or alone at the end
        (4, 7) => Some((0.5, 0.5)),
        (_, 5 | 7) => share_of((speaker + 1) % 2, speakers, fills),
        _ => share_of(speaker % 2, speakers, fills),
    }
}

enum OutputBackend {
    Uninitialized,
    Hardware {
        _stream: cpal::Stream,
        sample_rate: u32,
    },
    SoftwareClock {
        sample_rate: u32,
        last_tick: Instant,
        frac_frames: f64,
    },
}

impl OutputBackend {
    fn sample_rate(&self) -> u32 {
        match self {
            Self::Uninitialized => 48_000,
            Self::Hardware { sample_rate, .. } | Self::SoftwareClock { sample_rate, .. } => {
                *sample_rate
            }
        }
    }

    fn is_initialized(&self) -> bool {
        !matches!(self, Self::Uninitialized)
    }

    fn is_software(&self) -> bool {
        matches!(self, Self::SoftwareClock { .. })
    }
}

fn build_cpal_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    ring: Arc<AudioRingBuffer>,
    device_error: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            ring.pop_into_output(data, channels);
        },
        move |err| {
            tracing::warn!("cpal output stream error: {err}");
            device_error.store(true, Ordering::Release);
        },
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

fn try_open_hardware_output(
    ring: Arc<AudioRingBuffer>,
    device_error: Arc<AtomicBool>,
) -> Option<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let sample_format = supported.sample_format();
    let sample_rate = supported.sample_rate();
    let config: StreamConfig = supported.config();

    let result = match sample_format {
        SampleFormat::F32 => build_cpal_stream::<f32>(&device, config, ring, device_error),
        SampleFormat::I16 => build_cpal_stream::<i16>(&device, config, ring, device_error),
        SampleFormat::U16 => build_cpal_stream::<u16>(&device, config, ring, device_error),
        SampleFormat::I32 => build_cpal_stream::<i32>(&device, config, ring, device_error),
        SampleFormat::F64 => build_cpal_stream::<f64>(&device, config, ring, device_error),
        other => {
            tracing::debug!("unsupported default cpal sample format {other}; using software clock");
            return None;
        }
    };

    match result {
        Ok(stream) => Some((stream, sample_rate)),
        Err(err) => {
            tracing::warn!(
                "failed to open cpal output stream ({err}); falling back to software clock"
            );
            None
        }
    }
}

enum EngineMsg {
    Command(AudioCommand),
    TrackOpened {
        wanted: Wanted,
        result: Result<OpenedTrack, AudioError>,
    },
    PreloadReady {
        seq: u64,
        result: Result<OpenedTrack, AudioError>,
    },
    Shutdown,
}

/// What a `Load` asks for, until the song is open.
struct Wanted {
    /// Which `Load` that was. The same song can be loaded again.
    seq: u64,
    generation: u64,
    video_id: String,
    video: Option<VideoSource>,
    autoplay: bool,
    /// Where it has been made to go already.
    start_secs: f64,
}

/// The next song, which is opened before its turn.
struct Ahead {
    /// Once it is being opened.
    seq: Option<u64>,
    song: NextSong,
    /// Nothing until it is open.
    opened: Option<OpenedTrack>,
}

impl Ahead {
    fn is_ready(&self) -> bool {
        self.opened.as_ref().is_some_and(|opened| {
            opened.watch.as_ref().is_none_or(StreamWatch::is_ready)
                && opened.is_loaded_at(self.song.start_secs)
        })
    }
}

/// The song before, for as long as some of it is still to be heard.
struct Leaving {
    track: ActiveTrack,
    /// The song that comes after it, should someone go back.
    ahead: Ahead,
    /// Where the ring is once that one is heard.
    until: usize,
    /// How far the song before was by then.
    at_secs: f64,
    /// Both are mixed until this is over.
    fade: Option<Fade>,
    /// The next one is heard already.
    has_begun: bool,
    /// What went wrong with that one, which nobody knows of yet.
    trouble: Option<String>,
}

struct ActiveTrack {
    generation: u64,
    video_id: String,
    opened: OpenedTrack,
    video: Option<VideoSource>,
    decoded_pos_secs: f64,
    seek_discard_frames: usize,
    /// Where it goes on once it is loaded as far as that.
    jumps_to: Option<f64>,
    eof: bool,
    resampler: StereoHermiteResampler,
    /// What is decoded, at the rate of the output, and not in the mix yet.
    decoded: Vec<f32>,
    decode_errors: u32,
    /// Where in the ring it went back to the start of a loop, and where it was then.
    loop_wrap: Option<(usize, f64)>,
    /// It ended because of an error.
    failed: bool,
    /// It waits for more to be loaded.
    starved: bool,
}

impl ActiveTrack {
    fn new(
        generation: u64,
        video_id: String,
        video: Option<VideoSource>,
        opened: OpenedTrack,
    ) -> Self {
        Self {
            generation,
            video_id,
            video,
            decoded_pos_secs: 0.0,
            seek_discard_frames: opened.lead_frames,
            jumps_to: None,
            opened,
            eof: false,
            resampler: StereoHermiteResampler::new(),
            decoded: Vec::with_capacity(4096),
            decode_errors: 0,
            loop_wrap: None,
            failed: false,
            starved: false,
        }
    }

    fn can_go_on(&self) -> bool {
        if let Some(secs) = self.jumps_to {
            return self.opened.is_loaded_at(secs);
        }
        // It only jumps to what is there, and the watch has not heard of that yet
        let has_jumped = self.opened.has_jumped;
        self.eof || has_jumped || self.opened.watch.as_ref().is_none_or(StreamWatch::is_ready)
    }

    /// Whether it can jump there without waiting. What it has read already is there.
    fn can_jump_to(&self, secs: f64) -> bool {
        let was_read = self.jumps_to.is_none() && secs <= self.decoded_pos_secs;
        was_read || self.opened.is_loaded_at(secs)
    }

    /// How much of it is in the mix.
    fn mixed_secs(&self, out_rate: u32) -> f64 {
        let secs = self.jumps_to.unwrap_or(self.decoded_pos_secs);
        secs - (self.decoded.len() / 2) as f64 / f64::from(out_rate)
    }

    /// Decodes a single packet, and resamples it to the rate of the output. Stops at `end_secs`, and returns
    /// whether it got there.
    fn decode_packet(
        &mut self,
        out_rate: u32,
        end_secs: Option<f64>,
        scratch: &mut Scratch,
    ) -> Result<bool, String> {
        self.opened.has_jumped = false;
        let packet = loop {
            match self.opened.format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.opened.track_id => break packet,
                Ok(Some(_)) => {}
                Ok(None) => {
                    self.eof = true;
                    return Ok(false);
                }
                Err(SymphoniaError::ResetRequired) => self.opened.decoder.reset(),
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.eof = true;
                    return Ok(false);
                }
                Err(err) => return Err(format!("demux error: {err}")),
            }
        };

        let decoded = match self.opened.decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(SymphoniaError::DecodeError(msg)) => {
                self.decode_errors += 1;
                tracing::debug!("skipping corrupt audio packet ({msg})");
                if self.decode_errors > 32 {
                    return Err(format!("repeated decode error: {msg}"));
                }
                return Ok(false);
            }
            Err(SymphoniaError::ResetRequired) => {
                self.opened.decoder.reset();
                return Ok(false);
            }
            Err(err) => return Err(format!("decode error: {err}")),
        };
        self.decode_errors = 0;
        let src_rate = decoded.spec().rate().max(1);
        let src_channels = decoded.spec().channels().count().max(1);
        scratch.raw.clear();
        decoded.copy_to_vec_interleaved::<f32>(&mut scratch.raw);
        self.opened.sample_rate = src_rate;
        self.opened.channels = src_channels;
        downmix_to_stereo(&scratch.raw, src_channels, &mut scratch.stereo);

        // Discard leading samples after an accurate container seek, and what does not belong to the song.
        let (before, after) = self.opened.padding(&packet);
        let mut total_frames = (scratch.stereo.len() / 2).saturating_sub(after);
        let start_frame = total_frames.min(before.max(self.seek_discard_frames));
        self.seek_discard_frames = self.seek_discard_frames.saturating_sub(start_frame);

        // Sample-accurate end of a loop: truncate the block exactly there.
        let mut is_at_end = false;
        if let Some(end_secs) = end_secs
            && start_frame < total_frames
        {
            let kept_frames = total_frames - start_frame;
            let block_end = self.decoded_pos_secs + kept_frames as f64 / f64::from(src_rate);
            if block_end >= end_secs && self.decoded_pos_secs <= end_secs + 0.5 {
                let left_secs = (end_secs - self.decoded_pos_secs).max(0.0);
                let cut = (left_secs * f64::from(src_rate)).round() as usize;
                total_frames = start_frame + cut.min(kept_frames);
                is_at_end = true;
            }
        }

        let kept = &scratch.stereo[start_frame * 2..total_frames * 2];
        if src_rate == out_rate {
            self.decoded.extend_from_slice(kept);
        } else {
            let ratio = f64::from(src_rate) / f64::from(out_rate);
            self.resampler.process(kept, ratio, &mut self.decoded);
        }
        self.decoded_pos_secs += (kept.len() / 2) as f64 / f64::from(src_rate);
        // Only adjust tiny container rounding drift on bounded VOD tracks; never invent a
        // growing fake duration on live streams or unbounded tracks whose duration is 0.
        if !self.opened.is_live
            && self.opened.duration_secs > 0.0
            && self.decoded_pos_secs > self.opened.duration_secs
        {
            self.opened.duration_secs = self.decoded_pos_secs;
        }
        Ok(is_at_end)
    }

    /// The song as it was before anything of it was played, if it can go back there.
    fn unplayed(mut self) -> Option<OpenedTrack> {
        let watch = self.opened.watch.as_ref();
        if watch.is_some_and(StreamWatch::is_given_up) {
            return None;
        }
        jump(&mut self.opened, 0.0).ok()?;
        self.opened.decoder.reset();
        Some(self.opened)
    }
}

/// Room for a packet on its way to the mix.
#[derive(Default)]
struct Scratch {
    raw: Vec<f32>,
    stereo: Vec<f32>,
    mixed: Vec<f32>,
}

/// The place in the song that is the closest to that.
fn within(opened: &OpenedTrack, secs: f64) -> f64 {
    /// No sound starts at the very end, and readers find nothing there.
    const LAST_SOUND_SECS: f64 = 0.1;
    let mut target = secs;
    if opened.duration_secs > 0.0 {
        target = target.min(opened.duration_secs - LAST_SOUND_SECS);
    }
    target.max(0.0)
}

/// Has the song go on there, as far as it goes, and tells where that is. What lies before it may have to be
/// loaded first, and this waits for it.
fn jump(opened: &mut OpenedTrack, secs: f64) -> Result<(f64, SeekedTo), SymphoniaError> {
    let target = within(opened, secs);
    let time = Time::try_from_secs_f64(target)
        .ok_or(SymphoniaError::SeekError(SeekErrorKind::OutOfRange))?;
    let to = SeekTo::Time {
        time,
        track_id: Some(opened.track_id),
    };
    let has_jumped = std::mem::take(&mut opened.has_jumped);
    if has_jumped && opened.format.format_info().format == FORMAT_ID_MKV {
        // This reader keeps the first packet from there, and would take it for what is looked for now. Others
        // would have to load one.
        let _ = opened.format.next_packet();
    }
    let seeked = opened.format.seek(SeekMode::Accurate, to)?;
    opened.has_jumped = true;
    Ok((target, seeked))
}

/// Has a song that is not played yet go to where it is to start. A long one loads what it needs for that here,
/// so that the engine does not have to wait for it.
fn start_at(mut opened: OpenedTrack, start_secs: f64) -> Result<OpenedTrack, AudioError> {
    match jump(&mut opened, start_secs) {
        Ok(_) => {}
        // Playing it now would lose the place
        Err(SymphoniaError::IoError(err)) if err.kind() != std::io::ErrorKind::UnexpectedEof => {
            return Err(err.into());
        }
        // It starts at its beginning then, and not where it was before
        Err(_) => drop(jump(&mut opened, 0.0)),
    }
    Ok(opened)
}

fn sources_match(a: &AudioSource, b: &AudioSource) -> bool {
    match (a, b) {
        (
            AudioSource::LocalFile {
                path: p1,
                video_id: v1,
            },
            AudioSource::LocalFile {
                path: p2,
                video_id: v2,
            },
        ) => p1 == p2 && v1 == v2,
        (
            AudioSource::RemoteUrl {
                url: u1,
                video_id: v1,
                ..
            },
            AudioSource::RemoteUrl {
                url: u2,
                video_id: v2,
                ..
            },
        ) => u1 == u2 && v1 == v2,
        _ => false,
    }
}

/// Mixes arbitrary interleaved channel layout (`1`, `2`, or `>= 3` channels) into interleaved stereo.
fn downmix_to_stereo(src: &[f32], channels: usize, dst: &mut Vec<f32>) {
    dst.clear();
    if channels == 0 || src.is_empty() {
        return;
    }
    let frames = src.len() / channels;
    dst.reserve(frames * 2);

    match channels {
        2 => dst.extend_from_slice(&src[..frames * 2]),
        1 => {
            for &m in &src[..frames] {
                dst.push(m);
                dst.push(m);
            }
        }
        3 => {
            // FL, FR, FC
            for &[fl, fr, fc] in src.as_chunks::<3>().0 {
                let c = fc * 0.707_106_77;
                dst.push(fl + c);
                dst.push(fr + c);
            }
        }
        n => {
            // Standard multi-channel (e.g. 5.1: FL, FR, FC, LFE, RL, RR)
            for frame in src.chunks_exact(n) {
                let mut l = frame[0];
                let mut r = frame[1];
                if n >= 3 {
                    let c = frame[2] * 0.707_106_77;
                    l += c;
                    r += c;
                }
                if n >= 6 {
                    l += frame[4] * 0.5;
                    r += frame[5] * 0.5;
                }
                dst.push(l);
                dst.push(r);
            }
        }
    }
}

/// Unified pure-Rust Audio, DSP, FFT, and optional Video Engine.
pub struct AudioEngine {
    cmd_tx: Sender<EngineMsg>,
    event_tx: broadcast::Sender<AudioEvent>,
    latest_load_gen: Arc<AtomicU64>,
    seeks: AtomicU64,
    reading: Reading,
    clock: Arc<PlaybackClock>,
    screen: VideoScreen,
    worker: Option<JoinHandle<()>>,
}

/// The songs that are being read.
type Reading = Arc<Mutex<Vec<StreamWatch>>>;

impl AudioEngine {
    /// Starts the background audio worker thread and returns a handle to send commands and
    /// subscribe to events. The audio output device is opened lazily on first `Load`/`Play`.
    pub fn new() -> Self {
        Self::new_with_mode(false)
    }

    #[cfg(test)]
    pub(crate) fn new_headless() -> Self {
        Self::new_with_mode(true)
    }

    fn new_with_mode(force_software_clock: bool) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let latest_load_gen = Arc::new(AtomicU64::new(0));
        let clock = Arc::new(PlaybackClock::new());
        let screen = VideoScreen::new(Arc::clone(&clock));

        let worker_tx = cmd_tx.clone();
        let worker_events = event_tx.clone();
        let worker_gen = Arc::clone(&latest_load_gen);
        let reading = Reading::default();
        let worker_reading = Arc::clone(&reading);
        let worker_clock = Arc::clone(&clock);
        let worker_screen = screen.clone();

        let worker = thread::Builder::new()
            .name("ytmusic-audio-engine".into())
            .spawn(move || {
                let mut inner = EngineWorker::new(
                    worker_tx,
                    cmd_rx,
                    worker_events,
                    worker_gen,
                    worker_reading,
                    worker_clock,
                    worker_screen,
                    force_software_clock,
                );
                inner.run();
            })
            .expect("failed to spawn ytmusic-audio engine thread");

        Self {
            cmd_tx,
            event_tx,
            latest_load_gen,
            seeks: AtomicU64::new(0),
            reading,
            clock,
            screen,
            worker: Some(worker),
        }
    }

    /// Sends a control command to the audio engine.
    pub fn send(&self, cmd: AudioCommand) {
        if let AudioCommand::Load { generation, .. } = &cmd {
            self.latest_load_gen.store(*generation, Ordering::Release);
        }
        if matches!(cmd, AudioCommand::Seek { .. }) {
            self.seeks.fetch_add(1, Ordering::Relaxed);
        }
        // The engine may be waiting for more of a song that is not wanted any more
        if matches!(cmd, AudioCommand::Load { .. } | AudioCommand::Stop) {
            let mut reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
            for watch in reading.drain(..) {
                watch.give_up();
            }
        }
        let _ = self.cmd_tx.send(EngineMsg::Command(cmd));
    }

    /// Subscribes to live `AudioEvent` notifications (`StateChanged`, `Progress`, `NextBegan`, `TrackEnded`,
    /// `Spectrum`, `VideoReady`, `VideoLost`, `Error`).
    pub fn subscribe(&self) -> broadcast::Receiver<AudioEvent> {
        self.event_tx.subscribe()
    }

    /// Where the pictures of a video are, once there has been a `VideoReady`.
    pub fn screen(&self) -> VideoScreen {
        self.screen.clone()
    }

    /// How often it was sent elsewhere. A `Progress` with fewer `seeks` is about where it was before.
    pub fn seeks(&self) -> u64 {
        self.seeks.load(Ordering::Relaxed)
    }

    /// Returns the latest playback position in seconds from the shared atomic clock.
    pub fn position_secs(&self) -> f64 {
        self.clock.position()
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(EngineMsg::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct EngineWorker {
    self_tx: Sender<EngineMsg>,
    rx: Receiver<EngineMsg>,
    events: broadcast::Sender<AudioEvent>,
    latest_load_gen: Arc<AtomicU64>,
    reading: Reading,
    clock: Arc<PlaybackClock>,
    screen: VideoScreen,
    force_software_clock: bool,
    /// When the sound card was last looked for in vain.
    no_output_since: Option<Instant>,

    ring: Arc<AudioRingBuffer>,
    device_error: Arc<AtomicBool>,
    output: OutputBackend,
    dsp: AudioDsp,
    /// What the ring had no room for yet.
    pending_out: Vec<f32>,
    pending_offset: usize,

    state: PlaybackState,
    current_generation: u64,
    /// Counts the songs that were to be loaded.
    load_seq: u64,
    seeks: u64,
    pending_load_autoplay: Option<bool>,
    /// Where the song that is being opened is to start.
    pending_start_secs: f64,
    /// A video for the song that is being opened.
    pending_video: Option<VideoSource>,
    /// The song that is read. Its sound is heard a little later.
    track: Option<ActiveTrack>,
    leaving: Option<Leaving>,
    next: Option<Ahead>,
    /// A `Load` of a song that was being opened already, and the number of that.
    awaited: Option<(u64, Wanted)>,
    preload_seq: u64,

    loop_bounds: Option<LoopBounds>,
    spectrum_active: bool,
    video_active: bool,
    video_decoder: Option<VideoDecoder>,

    last_progress_emit: Instant,
    last_spectrum_emit: Instant,

    scratch: Scratch,
}

impl EngineWorker {
    #[allow(clippy::too_many_arguments)]
    fn new(
        self_tx: Sender<EngineMsg>,
        rx: Receiver<EngineMsg>,
        events: broadcast::Sender<AudioEvent>,
        latest_load_gen: Arc<AtomicU64>,
        reading: Reading,
        clock: Arc<PlaybackClock>,
        screen: VideoScreen,
        force_software_clock: bool,
    ) -> Self {
        let now = Instant::now();
        Self {
            self_tx,
            rx,
            events,
            latest_load_gen,
            reading,
            clock,
            screen,
            force_software_clock,
            no_output_since: None,
            ring: Arc::new(AudioRingBuffer::new()),
            device_error: Arc::new(AtomicBool::new(false)),
            output: OutputBackend::Uninitialized,
            dsp: AudioDsp::new(48_000),
            pending_out: Vec::with_capacity(4096),
            pending_offset: 0,
            state: PlaybackState::Stopped,
            current_generation: 0,
            load_seq: 0,
            seeks: 0,
            pending_load_autoplay: None,
            pending_start_secs: 0.0,
            pending_video: None,
            track: None,
            leaving: None,
            next: None,
            awaited: None,
            preload_seq: 0,
            loop_bounds: None,
            spectrum_active: false,
            video_active: false,
            video_decoder: None,
            last_progress_emit: now,
            last_spectrum_emit: now,
            scratch: Scratch::default(),
        }
    }

    fn run(&mut self) {
        loop {
            let timeout = if self.state == PlaybackState::Playing {
                Duration::from_millis(4)
            } else {
                Duration::from_millis(30)
            };

            match self.rx.recv_timeout(timeout) {
                Ok(msg) => {
                    if !self.handle_message(msg) {
                        break;
                    }
                    // Drain any burst of queued commands immediately before decoding.
                    while let Ok(more) = self.rx.try_recv() {
                        if !self.handle_message(more) {
                            self.cleanup();
                            return;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }

            if self.state == PlaybackState::Playing {
                self.tick_playing();
            }
        }

        self.cleanup();
    }

    fn cleanup(&mut self) {
        self.ring.set_playing(false);
        self.ring.flush();
        self.clock.set_playing(false);
        self.video_decoder = None;
        self.track = None;
        self.leaving = None;
        self.next = None;
        self.output = OutputBackend::Uninitialized;
    }

    fn emit(&self, event: AudioEvent) {
        let _ = self.events.send(event);
    }

    fn set_state(&mut self, generation: u64, new_state: PlaybackState) {
        let playing = new_state == PlaybackState::Playing;
        let is_news = self.state != new_state || self.current_generation != generation;
        if let Some(track) = self.track.as_mut().filter(|_| playing && is_news) {
            // It may have to wait before it is heard at all
            track.starved = track.jumps_to.is_some() && !track.can_go_on();
        }
        let waits = playing && self.track.as_ref().is_some_and(|track| track.starved);
        self.ring.set_playing(playing);
        self.clock.set_playing(playing && !waits);

        if playing && let OutputBackend::SoftwareClock { last_tick, .. } = &mut self.output {
            *last_tick = Instant::now();
        }

        if is_news {
            self.state = new_state;
            self.current_generation = generation;
            let state = if waits {
                PlaybackState::Buffering
            } else {
                new_state
            };
            self.emit(AudioEvent::StateChanged { generation, state });
        }
    }

    fn ensure_output_opened(&mut self) {
        if self.device_error.swap(false, Ordering::AcqRel) {
            self.output = OutputBackend::Uninitialized;
        }
        let look_again = self
            .no_output_since
            .is_some_and(|since| since.elapsed() >= OUTPUT_RETRY);
        if self.output.is_initialized() && !look_again {
            return;
        }
        self.no_output_since = (!self.force_software_clock).then(Instant::now);

        if !self.force_software_clock
            && let Some((stream, sample_rate)) =
                try_open_hardware_output(Arc::clone(&self.ring), Arc::clone(&self.device_error))
        {
            self.output = OutputBackend::Hardware {
                _stream: stream,
                sample_rate,
            };
            self.no_output_since = None;
            self.dsp.set_sample_rate(sample_rate);
            return;
        }
        if self.output.is_software() {
            return;
        }

        let sr = 48_000;
        self.output = OutputBackend::SoftwareClock {
            sample_rate: sr,
            last_tick: Instant::now(),
            frac_frames: 0.0,
        };
        self.dsp.set_sample_rate(sr);
    }

    fn handle_message(&mut self, msg: EngineMsg) -> bool {
        match msg {
            EngineMsg::Shutdown => return false,
            EngineMsg::Command(cmd) => self.handle_command(cmd),
            EngineMsg::TrackOpened { wanted, result } => {
                // Ignore stale openings superseded by a newer Load or Stop.
                if wanted.generation != self.latest_load_gen.load(Ordering::Acquire)
                    || wanted.seq != self.load_seq
                    || self.state != PlaybackState::Loading
                {
                    return true;
                }
                self.start(wanted, result);
            }
            EngineMsg::PreloadReady { seq, result } => {
                if let Some((_, wanted)) = self.awaited.take_if(|(awaited, _)| *awaited == seq) {
                    return self.handle_message(EngineMsg::TrackOpened { wanted, result });
                }
                // One that cannot be played is opened again when its turn comes, and then it is told why
                if let Some(ahead) = self.next.take_if(|ahead| ahead.seq == Some(seq))
                    && let Ok(opened) = result
                    && !opened.is_live
                {
                    self.next = Some(Ahead {
                        opened: Some(opened),
                        ..ahead
                    });
                }
            }
        }
        true
    }

    fn handle_command(&mut self, cmd: AudioCommand) {
        match cmd {
            AudioCommand::Load {
                generation,
                source,
                video,
                autoplay,
                start_secs,
            } => {
                // Skip immediately if a newer Load was already issued on AudioEngine::send.
                if generation != self.latest_load_gen.load(Ordering::Acquire) {
                    return;
                }

                // Immediately cancel any previous track & video decoder.
                self.ring.set_playing(false);
                self.clock.set_playing(false);
                self.let_go();
                self.awaited = None;
                self.pending_load_autoplay = Some(autoplay);
                self.pending_start_secs = start_secs.max(0.0);
                self.pending_video = None;
                self.set_state(generation, PlaybackState::Loading);

                self.load_seq += 1;
                let wanted = Wanted {
                    seq: self.load_seq,
                    generation,
                    video_id: source.video_id().to_string(),
                    video,
                    autoplay,
                    start_secs: 0.0,
                };

                // Fast path: reuse the next track if it is open already, or soon will be.
                let ahead = self.next.take();
                match ahead.filter(|ahead| sources_match(&ahead.song.source, &source)) {
                    Some(Ahead {
                        opened: Some(opened),
                        ..
                    }) => return self.start(wanted, Ok(opened)),
                    Some(Ahead { seq: Some(seq), .. }) => {
                        self.awaited = Some((seq, wanted));
                        return;
                    }
                    _ => {}
                }

                self.open_aside(wanted, move || open_audio_source(&source));
            }

            AudioCommand::PreloadNext(next) => self.open_ahead(next),

            AudioCommand::Play => {
                self.ensure_output_opened();
                if self.state == PlaybackState::Loading {
                    self.pending_load_autoplay = Some(true);
                    return;
                }
                let is_over = self.ring.len() == 0 && self.pending_samples() == 0;
                if let Some(track) = self.track.as_ref() {
                    let generation = self.current_generation;
                    if track.eof && is_over {
                        // Rewind if playing after reaching EOF.
                        self.seek_active_track(0.0, true);
                    }
                    self.set_state(generation, PlaybackState::Playing);
                    self.last_progress_emit = Instant::now();
                    self.last_spectrum_emit = Instant::now();
                }
            }

            AudioCommand::Pause => {
                if self.state == PlaybackState::Loading {
                    self.pending_load_autoplay = Some(false);
                    return;
                }
                if matches!(
                    self.state,
                    PlaybackState::Playing | PlaybackState::Buffering
                ) {
                    let generation = self.current_generation;
                    self.set_state(generation, PlaybackState::Paused);
                }
            }

            AudioCommand::Stop => {
                let generation = self.current_generation;
                self.pending_load_autoplay = None;
                self.ring.set_playing(false);
                self.clock.set_playing(false);
                self.clock.set_position(0.0);
                self.let_go();
                self.set_state(generation, PlaybackState::Stopped);
            }

            AudioCommand::Seek { generation, secs } => {
                self.seeks += 1;
                if generation == self.current_generation {
                    if self.state == PlaybackState::Loading {
                        self.pending_start_secs = secs.max(0.0);
                        return;
                    }
                    self.take_back();
                }
                let track = self.track.as_ref();
                if track.is_some_and(|track| track.generation == generation) {
                    self.seek_active_track(secs, true);
                }
            }

            AudioCommand::SetVolume(vol) => {
                self.dsp.set_volume(vol);
            }

            AudioCommand::SetMuted(muted) => {
                self.dsp.set_muted(muted);
            }

            AudioCommand::ApplySound(settings) => {
                self.clock.set_speed(settings.speed);
                let fills = &self.ring.fills;
                fills.store(settings.speaker_fill, Ordering::Relaxed);
                self.dsp.set_sound(settings);
            }

            AudioCommand::SetLoop(bounds) => {
                self.loop_bounds = bounds.filter(|b| b.b_secs > b.a_secs + 0.05);
                if self.loop_bounds.is_some() {
                    self.stay_in_song();
                    self.drop_leaving();
                }
            }

            AudioCommand::SetSpectrumActive(active) => {
                self.spectrum_active = active;
                self.dsp.set_spectrum_enabled(active);
                self.last_spectrum_emit = Instant::now();
            }

            AudioCommand::SetVideoActive(active) => {
                if self.video_active == active {
                    return;
                }
                self.video_active = active;
                if !active {
                    self.video_decoder = None;
                } else {
                    self.restart_video_if_active();
                }
            }

            AudioCommand::SetVideo { generation, video } => {
                if generation != self.current_generation {
                    return;
                }
                if let Some(track) = self.heard_mut() {
                    track.video = video;
                    self.restart_video_if_active();
                } else {
                    self.pending_video = video;
                }
            }
        }
    }

    /// Opens the next song, unless that is done already.
    fn open_ahead(&mut self, next: Option<NextSong>) {
        if let Some(leaving) = self.leaving.as_ref().filter(|leaving| !leaving.has_begun) {
            let generation = leaving.ahead.song.generation;
            if next
                .as_ref()
                .is_some_and(|next| next.generation == generation)
            {
                return;
            }
            self.stay_in_song();
        }
        let Some(song) = next else {
            self.next = None;
            return;
        };
        if let Some(ahead) = self.next.as_mut()
            && sources_match(&ahead.song.source, &song.source)
        {
            ahead.song = song;
            return;
        }
        // Reading one of these waits for the network, and another song plays
        if is_hls(&song.source) {
            self.next = None;
            return;
        }
        self.next = Some(Ahead {
            seq: None,
            song,
            opened: None,
        });
        self.open_next();
    }

    /// Opens the next song once this one is loaded, which comes first as it may be waited for.
    fn open_next(&mut self) {
        let track = self.track.as_ref();
        let watch = track.and_then(|track| track.opened.watch.as_ref());
        let is_loading = watch.is_some_and(|watch| !watch.is_done());
        let Some(ahead) = self.next.as_mut().filter(|ahead| ahead.seq.is_none()) else {
            return;
        };
        if is_loading && !ahead.song.source.is_local() {
            return;
        }
        self.preload_seq = self.preload_seq.wrapping_add(1);
        let seq = self.preload_seq;
        ahead.seq = Some(seq);
        let source = ahead.song.source.clone();
        let tx = self.self_tx.clone();
        let _ = thread::Builder::new()
            .name("ytmusic-audio-preload".into())
            .spawn(move || {
                let result = open_audio_source(&source);
                let _ = tx.send(EngineMsg::PreloadReady { seq, result });
            });
    }

    /// Begins the next song if it is there and its turn has come: when this one is read to its end, or so much
    /// earlier that both can be heard together.
    fn go_on(&mut self) -> bool {
        if self.leaving.is_some() || self.loop_bounds.is_some() {
            return false;
        }
        let out_rate = self.out_rate();
        let (Some(track), Some(ahead)) = (self.track.as_ref(), self.next.as_ref()) else {
            return false;
        };
        let Some(next) = ahead.opened.as_ref().filter(|_| ahead.is_ready()) else {
            return false;
        };
        let at_secs = track.mixed_secs(out_rate);
        let fade = if track.eof {
            None
        } else {
            let speed = f64::from(self.dsp.sound().speed);
            let wanted = f64::from(ahead.song.fade_secs);
            let lasts = track.opened.duration_secs;
            let left = (lasts - at_secs) / speed;
            let secs = fade_from_here(wanted, left, lasts / speed, next.duration_secs / speed);
            secs.map(|secs| Fade::new(secs * speed, out_rate))
        };
        let waits = track.jumps_to.is_some();
        if track.failed || track.opened.is_live || waits || (fade.is_none() && !track.eof) {
            return false;
        }

        let Some(mut ahead) = self.next.take() else {
            return false;
        };
        let (Some(opened), Some(track)) = (ahead.opened.take(), self.track.take()) else {
            return false;
        };
        let video_id = ahead.song.source.video_id().to_string();
        self.track = Some(ActiveTrack::new(
            ahead.song.generation,
            video_id,
            None,
            opened,
        ));
        let start_secs = ahead.song.start_secs;
        self.leaving = Some(Leaving {
            track,
            ahead,
            // The first frame of it has to be played
            until: self.write_mark().wrapping_add(2),
            at_secs,
            fade,
            has_begun: false,
            trouble: None,
        });
        self.note_reading();
        if start_secs > 0.01 {
            self.seek_active_track_inner(start_secs, false);
        }
        true
    }

    /// Tells that the next song has begun, once its first sound has left the ring.
    fn tell_if_next_began(&mut self) {
        let Some(leaving) = self.leaving.as_mut().filter(|leaving| !leaving.has_begun) else {
            return;
        };
        let is_silent = self.ring.len() == 0 && self.pending_out.is_empty();
        if self.ring.left_until(leaving.until) > 0 && !is_silent {
            return;
        }
        leaving.has_begun = true;
        let trouble = leaving.trouble.take();
        if leaving.fade.is_none() {
            self.drop_leaving();
        }
        let Some(next) = self.track.as_ref().map(|track| track.generation) else {
            return;
        };
        self.video_decoder = None;
        self.screen.clear();
        self.emit(AudioEvent::NextBegan {
            generation: self.current_generation,
            next,
        });
        self.set_state(next, self.state);
        self.tell_position();
        if let Some(message) = trouble {
            self.emit(AudioEvent::Error {
                generation: next,
                message,
            });
        }
    }

    /// Lets the song before end here.
    fn drop_leaving(&mut self) {
        if self.leaving.take().is_some() {
            self.note_reading();
        }
    }

    /// Makes the song that is heard the one that is read again, if the next one has been begun in the meantime.
    fn take_back(&mut self) {
        let Some(leaving) = self.leaving.take_if(|leaving| !leaving.has_begun) else {
            return;
        };
        let begun = self.track.replace(leaving.track);
        self.note_reading();
        self.flush_sound();
        let opened = begun.and_then(ActiveTrack::unplayed);
        self.next = opened.map(|opened| Ahead {
            opened: Some(opened),
            ..leaving.ahead
        });
    }

    /// The next song is not to follow after all, and the last of this one plays on.
    fn stay_in_song(&mut self) {
        if self.is_between_songs() {
            let position = self.current_playback_position();
            self.take_back();
            self.seek_active_track(position, true);
        }
    }

    /// Whether the next song is in the ring already, and nobody has heard of it yet.
    fn is_between_songs(&self) -> bool {
        let leaving = self.leaving.as_ref();
        leaving.is_some_and(|leaving| !leaving.has_begun)
    }

    /// Notes which songs the engine may have to wait for.
    fn note_reading(&self) {
        let leaving = self.leaving.as_ref().map(|leaving| &leaving.track);
        let watches = self.track.iter().chain(leaving);
        let watches = watches.filter_map(|track| track.opened.watch.clone());
        *self.reading.lock().unwrap_or_else(|e| e.into_inner()) = watches.collect();
    }

    /// Drops the song, and whatever of it is still to be heard.
    fn let_go(&mut self) {
        self.video_decoder = None;
        self.screen.clear();
        self.track = None;
        self.leaving = None;
        self.flush_sound();
    }

    fn flush_sound(&mut self) {
        self.ring.flush();
        self.dsp.reset();
        self.pending_out.clear();
        self.pending_offset = 0;
    }

    fn pending_samples(&self) -> usize {
        self.pending_out.len().saturating_sub(self.pending_offset)
    }

    /// Where in the ring the next sound goes.
    fn write_mark(&self) -> usize {
        let written = self.ring.write_pos.load(Ordering::Acquire);
        written.wrapping_add(self.pending_samples())
    }

    /// Opens a song on a thread of its own so commands stay instant while probing HTTP/disk.
    fn open_aside(
        &self,
        wanted: Wanted,
        open: impl FnOnce() -> Result<OpenedTrack, AudioError> + Send + 'static,
    ) {
        let tx = self.self_tx.clone();
        let latest = Arc::clone(&self.latest_load_gen);
        let _ = thread::Builder::new()
            .name("ytmusic-audio-loader".into())
            .spawn(move || {
                if latest.load(Ordering::Acquire) != wanted.generation {
                    return;
                }
                let result = open();
                if latest.load(Ordering::Acquire) != wanted.generation {
                    return;
                }
                let _ = tx.send(EngineMsg::TrackOpened { wanted, result });
            });
    }

    /// Starts a song that is open, once it is where it is to start. One that is loaded while it plays waits for
    /// that as it does for any jump.
    fn start(&mut self, mut wanted: Wanted, result: Result<OpenedTrack, AudioError>) {
        let secs = self.pending_start_secs;
        let is_there = std::mem::replace(&mut wanted.start_secs, secs) == secs;
        match result {
            Ok(opened) if !opened.is_live && !is_there && opened.watch.is_none() => {
                self.open_aside(wanted, move || start_at(opened, secs));
            }
            result => self.finish_load(wanted, result),
        }
    }

    fn finish_load(&mut self, wanted: Wanted, result: Result<OpenedTrack, AudioError>) {
        let Wanted {
            seq: _,
            generation,
            video_id,
            video,
            autoplay,
            start_secs,
        } = wanted;
        let autoplay = self.pending_load_autoplay.take().unwrap_or(autoplay);
        let opened = match result {
            Ok(opened) => opened,
            Err(err) => {
                self.emit(AudioEvent::Error {
                    generation,
                    message: err.to_string(),
                });
                self.set_state(generation, PlaybackState::Stopped);
                return;
            }
        };

        self.ensure_output_opened();
        self.dsp.set_sample_rate(self.output.sample_rate());
        self.flush_sound();

        let is_live = opened.is_live;
        let duration_secs = if is_live { 0.0 } else { opened.duration_secs };
        let video = self.pending_video.take().or(video);
        self.track = Some(ActiveTrack::new(generation, video_id, video, opened));
        self.note_reading();

        let initial_pos = if !is_live && start_secs > 0.01 {
            self.seek_active_track_inner(start_secs, true)
        } else {
            0.0
        };

        self.clock.set_position(initial_pos);

        // Pre-fill the ring buffer BEFORE unmuting the hardware callback so playback starts
        // with a full glitch-free audio cushion instead of underrunning on the first callback.
        if autoplay {
            self.fill_ring_buffer(24);
        }

        let target_state = if autoplay {
            PlaybackState::Playing
        } else {
            PlaybackState::Paused
        };
        self.set_state(generation, target_state);

        // Emit Progress once immediately on Load.
        self.emit(AudioEvent::Progress {
            generation,
            seeks: self.seeks,
            position_secs: initial_pos,
            duration_secs,
            is_live,
        });
        self.last_progress_emit = Instant::now();
        self.last_spectrum_emit = Instant::now();

        self.restart_video_if_active();
    }

    fn restart_video_if_active(&mut self) {
        self.video_decoder = None;
        if !self.video_active {
            return;
        }
        let Some(track) = self.heard() else {
            return;
        };
        let Some(source) = track.video.clone() else {
            return;
        };
        let duration_secs = if track.opened.is_live {
            0.0
        } else {
            track.opened.duration_secs
        };
        self.video_decoder = Some(VideoDecoder::spawn(
            track.generation,
            source,
            duration_secs,
            self.screen.clone(),
            self.events.clone(),
        ));
    }

    fn seek_active_track(&mut self, secs: f64, flush_pipeline: bool) {
        if self.track.as_ref().is_some_and(|t| t.opened.is_live) {
            return;
        }
        let pos = self.seek_active_track_inner(secs, flush_pipeline);
        let Some(track) = self.track.as_ref() else {
            return;
        };
        let generation = track.generation;
        let duration_secs = track.opened.duration_secs;
        let is_live = track.opened.is_live;
        self.clock.set_position(pos);
        self.emit(AudioEvent::Progress {
            generation,
            seeks: self.seeks,
            position_secs: pos,
            duration_secs,
            is_live,
        });
        self.last_progress_emit = Instant::now();
        self.restart_video_if_active();
    }

    fn seek_active_track_inner(&mut self, secs: f64, flush_pipeline: bool) -> f64 {
        let Some(track) = self.track.as_mut() else {
            return 0.0;
        };
        if track.opened.is_live {
            return track.decoded_pos_secs;
        }

        if !track.can_jump_to(secs) {
            // Nothing else would be answered while the engine waits for it here
            let position = within(&track.opened, secs);
            track.jumps_to = Some(position);
            track.eof = false;
            track.decoded.clear();
            if flush_pipeline {
                self.cut_off();
            }
            return position;
        }

        track.jumps_to = None;
        match jump(&mut track.opened, secs) {
            Ok((target, seeked)) => {
                track.opened.decoder.reset();
                track.eof = false;
                track.decode_errors = 0;

                let rel_ts = Timestamp::new(
                    seeked
                        .actual_ts
                        .get()
                        .saturating_sub(track.opened.start_ts.get()),
                );
                let actual_secs = track
                    .opened
                    .time_base
                    .and_then(|tb| tb.calc_time(rel_ts))
                    .map(|t| t.as_secs_f64())
                    .unwrap_or(target);

                if actual_secs < target {
                    let delta = (target - actual_secs).min(5.0);
                    track.seek_discard_frames =
                        (delta * track.opened.sample_rate.max(1) as f64).round() as usize;
                } else {
                    track.seek_discard_frames = 0;
                }

                track.decoded_pos_secs = target;

                track.decoded.clear();
                if flush_pipeline {
                    self.cut_off();
                }

                target
            }
            // It could not be loaded as far as that, and playing on from before would lose the place
            Err(SymphoniaError::IoError(err))
                if err.kind() != std::io::ErrorKind::UnexpectedEof =>
            {
                track.decoded_pos_secs = secs;
                self.fail_track(err.to_string());
                secs
            }
            Err(err) => {
                tracing::debug!("container seek to {secs:.2}s failed: {err}");
                track.decoded_pos_secs
            }
        }
    }

    /// Nothing of what was read so far is to be heard any more.
    fn cut_off(&mut self) {
        if let Some(track) = self.track.as_mut() {
            track.resampler.reset();
            track.loop_wrap = None;
        }
        self.drop_leaving();
        self.flush_sound();
    }

    /// The song that is heard, which is not always the one that is read. In a fade it is the new one.
    fn heard(&self) -> Option<&ActiveTrack> {
        let leaving = self.leaving.as_ref().filter(|leaving| !leaving.has_begun);
        let leaving = leaving.map(|leaving| &leaving.track);
        leaving.or(self.track.as_ref())
    }

    fn heard_mut(&mut self) -> Option<&mut ActiveTrack> {
        let leaving = self.leaving.as_mut().filter(|leaving| !leaving.has_begun);
        let leaving = leaving.map(|leaving| &mut leaving.track);
        leaving.or(self.track.as_mut())
    }

    fn out_rate(&self) -> u32 {
        self.output.sample_rate().max(8_000)
    }

    fn current_playback_position(&self) -> f64 {
        let Some(track) = self.heard() else {
            return 0.0;
        };
        let out_rate = self.output.sample_rate().max(1) as f64;
        let speed = self.dsp.sound().speed.clamp(0.25, 4.0) as f64;
        let secs = |samples: usize| (samples / 2) as f64 / out_rate * speed;

        if let Some((mark, at_secs)) = track.loop_wrap {
            let left = self.ring.left_until(mark);
            if left > 0 {
                return (at_secs - secs(left)).max(0.0);
            }
        }

        let (mixed_secs, queued) = match &self.leaving {
            Some(leaving) if !leaving.has_begun => {
                (leaving.at_secs, self.ring.left_until(leaving.until))
            }
            _ => (
                track.mixed_secs(self.out_rate()),
                self.ring.len() + self.pending_samples(),
            ),
        };
        let pos = (mixed_secs - secs(queued)).max(0.0);
        if !track.opened.is_live && track.opened.duration_secs > 0.0 {
            pos.min(track.opened.duration_secs)
        } else {
            pos
        }
    }

    fn tick_playing(&mut self) {
        // Recover lazily if the hardware audio device reported an error/disconnect.
        if self.device_error.load(Ordering::Acquire) || self.no_output_since.is_some() {
            self.ensure_output_opened();
            self.ring.set_playing(true);
        }

        // Advance headless software clock if running without a hardware output device.
        if let OutputBackend::SoftwareClock {
            sample_rate,
            last_tick,
            frac_frames,
        } = &mut self.output
        {
            let now = Instant::now();
            let elapsed = now.duration_since(*last_tick).as_secs_f64();
            *last_tick = now;
            *frac_frames += elapsed * (*sample_rate as f64);
            let whole = frac_frames.floor() as usize;
            if whole > 0 {
                *frac_frames -= whole as f64;
                self.ring.drain_frames(whole);
            }
        }

        self.keep_playing();
    }

    /// Fills up what has been played of the ring, and tells what that has led to.
    fn keep_playing(&mut self) {
        self.open_next();
        // Decode & process audio until the ring buffer reaches TARGET_BUFFER_SAMPLES or EOF.
        self.fill_ring_buffer(24);
        self.tell_if_next_began();

        // Check whether EOF has completely drained through the output ring buffer.
        let track_finished = !self.is_between_songs()
            && self.track.as_ref().is_some_and(|track| track.eof)
            && self.pending_samples() == 0
            && self.ring.len() == 0;

        if track_finished
            && let Some(track) = self.track.as_ref()
            && track.failed
        {
            // What to do now is up to the app
            let generation = track.generation;
            self.video_decoder = None;
            self.set_state(generation, PlaybackState::Loading);
            return;
        }

        if track_finished {
            // If an A-B loop is active and B was at/beyond EOF, loop seamlessly back to A.
            if let Some(bounds) = self.loop_bounds {
                self.seek_active_track_inner(bounds.a_secs, false);
                self.restart_video_if_active();
                return;
            }

            let Some(track) = self.track.as_ref() else {
                return;
            };
            let generation = track.generation;
            let video_id = track.video_id.clone();
            let is_live = track.opened.is_live;
            let final_pos = if is_live {
                track.decoded_pos_secs
            } else {
                track.opened.duration_secs.max(track.decoded_pos_secs)
            };
            let duration_secs = if is_live {
                0.0
            } else {
                track.opened.duration_secs.max(final_pos)
            };

            self.clock.set_position(final_pos);
            self.video_decoder = None;
            self.emit(AudioEvent::Progress {
                generation,
                seeks: self.seeks,
                position_secs: final_pos,
                duration_secs,
                is_live,
            });
            self.set_state(generation, PlaybackState::Stopped);
            self.emit(AudioEvent::TrackEnded {
                generation,
                video_id,
            });
            return;
        }

        self.tell_if_starved();

        // Update atomic clock & emit periodic Progress (~15 Hz) and Spectrum (~30 Hz) ONLY while Playing.
        let now = Instant::now();
        if now.duration_since(self.last_progress_emit) >= PROGRESS_INTERVAL {
            self.tell_position();
        } else {
            self.clock.set_position(self.current_playback_position());
        }

        if self.spectrum_active && now.duration_since(self.last_spectrum_emit) >= SPECTRUM_INTERVAL
        {
            self.last_spectrum_emit = now;
            let frame = self.dsp.compute_spectrum();
            self.emit(AudioEvent::Spectrum(frame));
        }
    }

    fn tell_position(&mut self) {
        let position_secs = self.current_playback_position();
        let Some(track) = self.heard() else {
            return;
        };
        let is_live = track.opened.is_live;
        let progress = AudioEvent::Progress {
            generation: track.generation,
            seeks: self.seeks,
            position_secs,
            duration_secs: if is_live {
                0.0
            } else {
                track.opened.duration_secs
            },
            is_live,
        };
        self.clock.set_position(position_secs);
        self.emit(progress);
        self.last_progress_emit = Instant::now();
    }

    /// Tells when the sound stops because the rest is not there yet, and when it goes on.
    fn tell_if_starved(&mut self) {
        let is_empty = self.ring.len() == 0 && self.pending_samples() == 0;
        if self.is_between_songs() {
            return;
        }
        let Some(track) = self.track.as_mut() else {
            return;
        };
        let starved = !track.can_go_on() && (track.starved || is_empty);
        if starved == track.starved {
            return;
        }
        track.starved = starved;
        let generation = track.generation;
        self.clock.set_playing(!starved);
        self.emit(AudioEvent::StateChanged {
            generation,
            state: if starved {
                PlaybackState::Buffering
            } else {
                PlaybackState::Playing
            },
        });
    }

    /// Ends the song because it cannot be read any further.
    fn fail_track(&mut self, message: String) {
        let Some(track) = self.track.as_mut() else {
            return;
        };
        track.eof = true;
        track.failed = true;
        let generation = track.generation;
        let watch = track.opened.watch.as_ref();
        if watch.is_some_and(StreamWatch::is_given_up) {
            return;
        }
        match self.leaving.as_mut() {
            Some(leaving) if !leaving.has_begun => leaving.trouble = Some(message),
            _ => self.emit(AudioEvent::Error {
                generation,
                message,
            }),
        }
    }

    /// Decodes packets and pushes interleaved stereo samples into the lock-free ring until
    /// `TARGET_BUFFER_SAMPLES` is reached, the music is over, or `max_packets` have been processed.
    fn fill_ring_buffer(&mut self, max_packets: usize) {
        for _ in 0..max_packets {
            if self.ring.len() >= TARGET_BUFFER_SAMPLES {
                break;
            }
            if self.push_pending() {
                continue;
            }
            if self.leaving.as_ref().is_some_and(|old| old.fade.is_some()) {
                if !self.fade_on() {
                    break;
                }
                continue;
            }
            if self.process_decoded() || self.go_on() {
                continue;
            }
            let can_go_on = |track: &ActiveTrack| !track.eof && track.can_go_on();
            if !self.track.as_ref().is_some_and(can_go_on) {
                break;
            }
            self.decode_one_packet();
        }
    }

    /// Hands over to the ring what it has room for. Returns whether that was anything.
    fn push_pending(&mut self) -> bool {
        let written = self
            .ring
            .push_slice(&self.pending_out[self.pending_offset..]);
        self.pending_offset += written;
        if self.pending_offset >= self.pending_out.len() {
            self.pending_out.clear();
            self.pending_offset = 0;
        }
        written > 0
    }

    /// Decodes a single packet of the song that is read, and wraps to the start of an A–B loop where that ends.
    fn decode_one_packet(&mut self) {
        let out_rate = self.out_rate();
        let Some(track) = self.track.as_mut() else {
            return;
        };
        if let Some(secs) = track.jumps_to {
            self.seek_active_track_inner(secs, false);
            return;
        }
        let bounds = self.loop_bounds.filter(|_| !track.opened.is_live);
        let end_secs = bounds.map(|bounds| bounds.b_secs);
        let wraps = match track.decode_packet(out_rate, end_secs, &mut self.scratch) {
            Ok(is_at_end) => bounds.filter(|_| is_at_end),
            Err(message) => return self.fail_track(message),
        };

        if let Some(bounds) = wraps {
            self.process_decoded();
            let mark = self.write_mark();
            self.seek_active_track_inner(bounds.a_secs, false);
            if let Some(track) = self.track.as_mut() {
                track.loop_wrap = Some((mark, bounds.b_secs));
            }
            self.restart_video_if_active();
        }
    }

    /// Runs what is decoded through `AudioDsp` and hands it over to the ring. Returns whether that was anything.
    fn process_decoded(&mut self) -> bool {
        let Some(track) = self
            .track
            .as_mut()
            .filter(|track| !track.decoded.is_empty())
        else {
            return false;
        };
        self.dsp.process(&track.decoded, &mut self.pending_out);
        track.decoded.clear();
        self.push_pending();
        true
    }

    /// Does the next bit of a fade. Returns whether it can go on with that.
    fn fade_on(&mut self) -> bool {
        let out_rate = self.out_rate();
        let (Some(track), Some(leaving)) = (self.track.as_ref(), self.leaving.as_mut()) else {
            return false;
        };
        let Some(fade) = leaving.fade.as_mut() else {
            return false;
        };
        let old = &mut leaving.track;
        if fade.frames_left() == 0 || (track.eof && track.decoded.is_empty()) {
            leaving.fade = None;
            if leaving.has_begun {
                self.drop_leaving();
            }
        } else if track.decoded.is_empty() {
            if !track.can_go_on() {
                return false;
            }
            self.decode_one_packet();
        } else if old.decoded.len() < track.decoded.len() && !old.eof && old.can_go_on() {
            // It is almost over, and nobody would look for the rest of it
            if let Err(message) = old.decode_packet(out_rate, None, &mut self.scratch) {
                tracing::debug!("the last of a song is missing: {message}");
                old.eof = true;
            }
        } else if let Some(track) = self.track.as_mut() {
            let mixed = &mut self.scratch.mixed;
            mixed.clear();
            let samples = fade.mix(&old.decoded, &track.decoded, mixed) * 2;
            track.decoded.drain(..samples);
            old.decoded.drain(..samples.min(old.decoded.len()));
            self.dsp.process(mixed, &mut self.pending_out);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::tests::spawn_mock_http_server;
    use std::io::Write;
    use std::net::TcpStream;
    use std::path::PathBuf;
    use ytmusic_core::SoundSettings;

    /// Writes a valid 16-bit stereo PCM WAV file to a temporary path for end-to-end engine tests.
    fn write_test_wav(name: &str, sample_rate: u32, duration_secs: f32, freq_hz: f32) -> PathBuf {
        let frames = (sample_rate as f32 * duration_secs) as usize;
        let data_bytes = (frames * 2 * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);

        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&2u16.to_le_bytes()); // Stereo
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&(sample_rate * 4).to_le_bytes()); // Byte rate
        buf.extend_from_slice(&4u16.to_le_bytes()); // Block align
        buf.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());

        for n in 0..frames {
            let v = if freq_hz > 0.0 {
                (0.5 * (2.0 * std::f32::consts::PI * freq_hz * n as f32 / sample_rate as f32).sin()
                    * i16::MAX as f32) as i16
            } else {
                0
            };
            buf.extend_from_slice(&v.to_le_bytes());
            buf.extend_from_slice(&v.to_le_bytes());
        }

        let path = std::env::temp_dir().join(format!(
            "ytmusic-audio-test-{}-{}.wav",
            std::process::id(),
            name
        ));
        let mut file = std::fs::File::create(&path).expect("create temp wav");
        file.write_all(&buf).expect("write temp wav");
        path
    }

    #[test]
    fn stereo_music_fills_every_speaker_when_asked() {
        let ring = AudioRingBuffer::new();
        ring.set_playing(true);
        let heard = |speakers: usize| {
            ring.push_slice(&[0.8, -0.4]);
            let mut out = vec![9.0_f32; speakers];
            ring.pop_into_output(&mut out, speakers);
            out
        };
        let (l, r, m) = (0.8, -0.4, 0.2);
        let near = |heard: Vec<f32>, wanted: &[f32]| {
            heard.len() == wanted.len()
                && heard.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-6)
        };
        assert!(near(heard(6), &[l, r, 0.0, 0.0, 0.0, 0.0]));
        ring.fills.store(true, Ordering::Relaxed);
        assert!(near(heard(2), &[l, r]));
        assert!(near(heard(4), &[l, r, l, r]));
        assert!(near(heard(5), &[l, r, m, l, r]));
        assert!(near(heard(6), &[l, r, m, m, l, r]));
        assert!(near(heard(7), &[l, r, m, m, m, l, r]));
        assert!(near(heard(8), &[l, r, m, m, l, r, l, r]));
    }

    #[test]
    fn ring_buffer_push_pop_and_flush_are_safe_and_exact() {
        let ring = AudioRingBuffer::new();
        ring.set_playing(true);

        let input = [0.25_f32, -0.25, 0.5, -0.5, 0.75, -0.75];
        assert_eq!(ring.push_slice(&input), 6);
        assert_eq!(ring.len(), 6);

        let mut out = [0.0_f32; 6];
        ring.pop_into_output(&mut out, 2);
        assert_eq!(out, input);
        assert_eq!(ring.len(), 0);

        assert_eq!(ring.push_slice(&input), 6);
        ring.flush();
        assert_eq!(ring.len(), 0);
    }

    #[test]
    fn engine_loads_plays_pauses_without_pause_spam_and_emits_track_ended() {
        let wav_path = write_test_wav("playback", 44_100, 0.35, 1_000.0);
        let engine = AudioEngine::new_headless();
        let mut rx = engine.subscribe();

        engine.send(AudioCommand::SetSpectrumActive(true));
        engine.send(AudioCommand::Load {
            generation: 1,
            source: AudioSource::LocalFile {
                path: wav_path.clone(),
                video_id: "test-wav-1".into(),
            },
            video: None,
            autoplay: false,
            start_secs: 0.0,
        });

        // Wait until Loaded -> Paused + initial Progress.
        let mut saw_loading = false;
        let mut saw_paused = false;
        let mut initial_progress_count = 0;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !(saw_paused && initial_progress_count >= 1) {
            match rx.try_recv() {
                Ok(AudioEvent::StateChanged {
                    generation: 1,
                    state: PlaybackState::Loading,
                }) => saw_loading = true,
                Ok(AudioEvent::StateChanged {
                    generation: 1,
                    state: PlaybackState::Paused,
                }) => saw_paused = true,
                Ok(AudioEvent::Progress { generation: 1, .. }) => initial_progress_count += 1,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert!(saw_loading && saw_paused && initial_progress_count == 1);

        // Verify ZERO progress spam while paused for 200 ms.
        thread::sleep(Duration::from_millis(200));
        let mut paused_progress_events = 0;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, AudioEvent::Progress { .. }) {
                paused_progress_events += 1;
            }
        }
        assert_eq!(
            paused_progress_events, 0,
            "engine must not spam Progress events while paused"
        );

        // Play to completion and verify Progress, Spectrum, and TrackEnded.
        engine.send(AudioCommand::Play);
        let mut saw_playing = false;
        let mut saw_spectrum = false;
        let mut saw_ended = false;
        let play_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < play_deadline && !saw_ended {
            match rx.try_recv() {
                Ok(AudioEvent::StateChanged {
                    generation: 1,
                    state: PlaybackState::Playing,
                }) => saw_playing = true,
                Ok(AudioEvent::Spectrum(_)) => saw_spectrum = true,
                Ok(AudioEvent::TrackEnded {
                    generation: 1,
                    video_id,
                }) if video_id == "test-wav-1" => saw_ended = true,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }

        let _ = std::fs::remove_file(&wav_path);

        assert!(saw_playing, "expected Playing state");
        assert!(
            saw_spectrum,
            "expected Spectrum event while active and playing"
        );
        assert!(saw_ended, "expected TrackEnded event after track finishes");
    }

    #[test]
    fn engine_seek_updates_position_and_cancels_stale_generation() {
        let wav_path = write_test_wav("seek", 48_000, 1.0, 440.0);
        let engine = AudioEngine::new_headless();
        let mut rx = engine.subscribe();

        // Issue generation 1 and immediately supersede with generation 2.
        engine.send(AudioCommand::Load {
            generation: 1,
            source: AudioSource::LocalFile {
                path: wav_path.clone(),
                video_id: "stale".into(),
            },
            video: None,
            autoplay: false,
            start_secs: 0.0,
        });
        engine.send(AudioCommand::Load {
            generation: 2,
            source: AudioSource::LocalFile {
                path: wav_path.clone(),
                video_id: "fresh".into(),
            },
            video: None,
            autoplay: false,
            start_secs: 0.0,
        });

        let mut ready_gen2 = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !ready_gen2 {
            match rx.try_recv() {
                Ok(AudioEvent::StateChanged {
                    generation: 2,
                    state: PlaybackState::Paused,
                }) => ready_gen2 = true,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert!(ready_gen2, "generation 2 should load cleanly");

        // Seek to 0.5s while paused -> should emit one immediate Progress at ~0.5s, and what it
        // reports from the place before can be told from that.
        for secs in [0.1, 0.5] {
            engine.send(AudioCommand::Seek {
                generation: 2,
                secs,
            });
        }
        let mut seek_pos = None;
        let seek_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < seek_deadline && seek_pos.is_none() {
            match rx.try_recv() {
                Ok(AudioEvent::Progress {
                    generation: 2,
                    seeks,
                    position_secs,
                    ..
                }) if seeks == engine.seeks() => seek_pos = Some(position_secs),
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }

        let _ = std::fs::remove_file(&wav_path);

        let pos = seek_pos.expect("expected immediate Progress event after Seek");
        assert!(
            (pos - 0.5).abs() < 0.05,
            "expected seek near 0.5s, got {pos}"
        );
    }

    /// The next place that is told of, or what went wrong.
    fn next_place(rx: &mut broadcast::Receiver<AudioEvent>) -> Result<f64, String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(AudioEvent::Progress { position_secs, .. }) => return Ok(position_secs),
                Ok(AudioEvent::Error { message, .. }) => return Err(message),
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("nothing was told");
    }

    fn load(generation: u64, source: &AudioSource, start_secs: f64) -> AudioCommand {
        AudioCommand::Load {
            generation,
            source: source.clone(),
            video: None,
            autoplay: false,
            start_secs,
        }
    }

    /// A song from a server that answers `requests` times, and nobody before the other one is dropped.
    fn remote(song: Vec<u8>, ext: &str, length: u64, requests: usize) -> (AudioSource, TcpStream) {
        let (url, _) = spawn_mock_http_server(song, true, requests + 1);
        let first = TcpStream::connect(url.split('/').nth(2).unwrap()).unwrap();
        let source = AudioSource::RemoteUrl {
            url,
            headers: Vec::new(),
            content_length: Some(length),
            ext_hint: Some(ext.into()),
            video_id: "remote".into(),
        };
        (source, first)
    }

    #[test]
    fn a_jump_counts_while_the_song_is_being_opened() {
        let path = write_test_wav("opening", 48_000, 1.0, 440.0);
        let song = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let engine = AudioEngine::new_headless();
        let mut rx = engine.subscribe();
        for (generation, jump, place) in
            [(1, None, 0.5), (2, Some(0.25), 0.25), (3, Some(0.0), 0.0)]
        {
            let (source, first) = remote(song.clone(), "wav", song.len() as u64, 1);
            engine.send(load(generation, &source, 0.5));
            if let Some(secs) = jump {
                engine.send(AudioCommand::Seek { generation, secs });
            }
            drop(first);
            assert_eq!(next_place(&mut rx), Ok(place));
        }
    }

    #[test]
    fn a_jump_leaves_nothing_of_the_one_before() {
        // ffmpeg -f lavfi -i anullsrc=r=48000:cl=mono -t 8 -c:a libopus -b:a 6k -cluster_time_limit 1000
        let source = AudioSource::LocalFile {
            path: concat!(env!("CARGO_MANIFEST_DIR"), "/src/silence.webm").into(),
            video_id: "silence".into(),
        };
        let packets_after = |jumps: &[f64]| {
            let mut song = open_audio_source(&source).unwrap();
            for to in jumps {
                jump(&mut song, *to).unwrap();
            }
            [(); 4].map(|()| song.format.next_packet().unwrap().unwrap().pts)
        };
        assert_eq!(packets_after(&[6.5, 2.5]), packets_after(&[2.5]));
        assert_eq!(packets_after(&[2.5, 2.5]), packets_after(&[2.5]));

        // One that cannot get there starts at its beginning
        let mut song = open_audio_source(&source).unwrap();
        let end = song.duration_secs;
        assert!(jump(&mut song, end).is_ok());
        song.duration_secs = 100.0;
        let mut song = start_at(song, 90.0).unwrap();
        let first = song.format.next_packet().unwrap().unwrap().pts;
        assert_eq!(first, packets_after(&[])[0]);
    }

    #[test]
    fn a_song_that_is_loaded_again_does_not_come_from_the_first_try() {
        let mut bench = Bench::new();
        let first = bench.song("first-try", 48_000, 0.5, 440.0);
        let second = bench.song("second-try", 48_000, 0.5, 440.0);
        bench.send(load(1, &first, 0.0));
        let late = bench.worker.rx.recv_timeout(Duration::from_secs(5));
        bench.send(load(1, &second, 0.0));
        bench.worker.handle_message(late.expect("a song opens"));
        assert!(bench.worker.track.is_none());
        bench.wait_for_loader();
        assert_eq!(bench.worker.track.as_ref().unwrap().video_id, "second-try");
    }

    /// Twelve minutes of silence, whose frames have to be read one by one to get anywhere.
    #[test]
    fn a_start_that_cannot_be_loaded_is_an_error() {
        const FRAMES: usize = 28_000;
        let mut frame = [0_u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        let mut song = frame.repeat(FRAMES);
        // The first one tells how many there are
        song[36..44].copy_from_slice(b"Info\0\0\0\x01");
        song[44..48].copy_from_slice(&(FRAMES as u32 - 1).to_be_bytes());

        let engine = AudioEngine::new_headless();
        let mut rx = engine.subscribe();
        for (generation, start, moved_to) in [(1, 400.0, None), (2, 0.0, Some(400.0))] {
            // It is loaded in three pieces, and only the first arrives
            let (source, first) = remote(song.clone(), "mp3", 25 * 1024 * 1024, 1);
            engine.send(load(generation, &source, start));
            if let Some(secs) = moved_to {
                engine.send(AudioCommand::Seek { generation, secs });
            }
            drop(first);
            assert!(next_place(&mut rx).is_err());
        }
    }

    #[test]
    fn engine_ab_loop_and_the_song_after_it_work_cleanly() {
        let wav_a = write_test_wav("loop-a", 48_000, 0.8, 330.0);
        let wav_b = write_test_wav("preload-b", 48_000, 0.3, 660.0);

        let engine = AudioEngine::new_headless();
        let mut rx = engine.subscribe();

        engine.send(AudioCommand::SetLoop(Some(LoopBounds {
            a_secs: 0.05,
            b_secs: 0.20,
        })));
        engine.send(AudioCommand::Load {
            generation: 10,
            source: AudioSource::LocalFile {
                path: wav_a.clone(),
                video_id: "track-a".into(),
            },
            video: None,
            autoplay: true,
            start_secs: 0.05,
        });

        // Play for ~380 ms (more than 2 full A-B loop cycles): track must not end and must stay bounded.
        let loop_end = Instant::now() + Duration::from_millis(380);
        let mut max_pos = 0.0_f64;
        let mut saw_ended = false;
        while Instant::now() < loop_end {
            match rx.try_recv() {
                Ok(AudioEvent::Progress {
                    generation: 10,
                    position_secs,
                    ..
                }) => {
                    if position_secs > max_pos {
                        max_pos = position_secs;
                    }
                }
                Ok(AudioEvent::TrackEnded { generation: 10, .. }) => saw_ended = true,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }
        assert!(!saw_ended, "A-B loop must prevent TrackEnded");
        assert!(
            max_pos <= 0.28,
            "A-B loop must keep playback within loop bounds (max_pos={max_pos})"
        );

        // Now clear loop and load track B -> should transition cleanly to Playing.
        engine.send(AudioCommand::SetLoop(None));
        engine.send(AudioCommand::Load {
            generation: 11,
            source: AudioSource::LocalFile {
                path: wav_b.clone(),
                video_id: "track-b".into(),
            },
            video: None,
            autoplay: true,
            start_secs: 0.0,
        });

        let mut saw_b_playing = false;
        let b_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < b_deadline && !saw_b_playing {
            match rx.try_recv() {
                Ok(AudioEvent::StateChanged {
                    generation: 11,
                    state: PlaybackState::Playing,
                }) => saw_b_playing = true,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }

        let _ = std::fs::remove_file(&wav_a);
        let _ = std::fs::remove_file(&wav_b);

        assert!(saw_b_playing, "track B must transition cleanly to Playing");
    }

    /// Plays without a clock: the sound is taken out of the ring piece by piece, and kept.
    struct Bench {
        worker: EngineWorker,
        events: broadcast::Receiver<AudioEvent>,
        heard: Vec<f32>,
        told: Vec<AudioEvent>,
        files: Vec<PathBuf>,
    }

    impl Bench {
        const RATE: usize = 48_000;
        /// What a sound card asks for at a time.
        const PIECE: usize = 480;

        fn new() -> Self {
            let (tx, rx) = mpsc::channel();
            let (event_tx, events) = broadcast::channel(4096);
            let clock = Arc::new(PlaybackClock::new());
            let screen = VideoScreen::new(Arc::clone(&clock));
            let worker = EngineWorker::new(
                tx,
                rx,
                event_tx,
                Arc::default(),
                Reading::default(),
                clock,
                screen,
                true,
            );
            Self {
                worker,
                events,
                heard: Vec::new(),
                told: Vec::new(),
                files: Vec::new(),
            }
        }

        fn song(&mut self, name: &str, rate: u32, secs: f32, freq_hz: f32) -> AudioSource {
            let path = write_test_wav(name, rate, secs, freq_hz);
            self.files.push(path.clone());
            AudioSource::LocalFile {
                path,
                video_id: name.into(),
            }
        }

        fn send(&mut self, command: AudioCommand) {
            if let AudioCommand::Load { generation, .. } = &command {
                let latest = &self.worker.latest_load_gen;
                latest.store(*generation, Ordering::Release);
            }
            self.worker.handle_command(command);
        }

        fn load(&mut self, generation: u64, source: &AudioSource) {
            self.send(AudioCommand::Load {
                generation,
                source: source.clone(),
                video: None,
                autoplay: true,
                start_secs: 0.0,
            });
            while self.worker.state == PlaybackState::Loading {
                self.wait_for_loader();
            }
        }

        /// Waits until the song can go on, without having it do so.
        fn wait_for_rest(&self) {
            let track = self.worker.track.as_ref().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !track.can_go_on() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
        }

        fn states(&self) -> Vec<PlaybackState> {
            let state = |event: &AudioEvent| match event {
                AudioEvent::StateChanged { state, .. } => Some(*state),
                _ => None,
            };
            self.told.iter().filter_map(state).collect()
        }

        /// Whether the last thing told was that it waits for more of the song.
        fn is_waiting(&self) -> bool {
            self.states().last() == Some(&PlaybackState::Buffering)
        }

        fn ahead(&mut self, generation: u64, source: &AudioSource, fade_secs: u8) {
            self.ahead_from(0.0, generation, source, fade_secs);
        }

        fn ahead_from(
            &mut self,
            start_secs: f64,
            generation: u64,
            source: &AudioSource,
            fade_secs: u8,
        ) {
            self.send(AudioCommand::PreloadNext(Some(NextSong {
                generation,
                source: source.clone(),
                start_secs,
                fade_secs,
            })));
        }

        fn ahead_and_open(&mut self, generation: u64, source: &AudioSource) {
            self.ahead(generation, source, 0);
            self.wait_for_loader();
        }

        /// Two songs of six seconds, the second of which is to fade in for two.
        fn fading(name: &str) -> (Self, [AudioSource; 2]) {
            let mut bench = Self::new();
            let first = bench.song(&format!("{name}-a"), 48_000, 6.0, 300.0);
            let second = bench.song(&format!("{name}-b"), 44_100, 6.0, 900.0);
            bench.load(1, &first);
            bench.ahead(2, &second, 2);
            bench.wait_for_loader();
            (bench, [first, second])
        }

        fn wait_for_loader(&mut self) {
            let opened = self.worker.rx.recv_timeout(Duration::from_secs(5));
            self.worker.handle_message(opened.expect("a song opens"));
        }

        fn play(&mut self, secs: f64) {
            let pieces = (secs * Self::RATE as f64 / Self::PIECE as f64).round() as usize;
            for _ in 0..pieces {
                let mut piece = [0.0_f32; Self::PIECE * 2];
                self.worker.ring.pop_into_output(&mut piece, 2);
                self.heard.extend(piece);
                if self.worker.state == PlaybackState::Playing {
                    self.worker.keep_playing();
                }
            }
            self.told
                .extend(std::iter::from_fn(|| self.events.try_recv().ok()));
        }

        fn seek(&mut self, generation: u64, secs: f64) {
            self.send(AudioCommand::Seek { generation, secs });
        }

        fn position(&self) -> f64 {
            self.worker.current_playback_position()
        }

        /// Changes from one song to the next, as the song before and the one that began.
        fn changes(&self) -> Vec<(u64, u64)> {
            let change = |event: &AudioEvent| match event {
                AudioEvent::NextBegan { generation, next } => Some((*generation, *next)),
                _ => None,
            };
            self.told.iter().filter_map(change).collect()
        }

        fn ended(&self) -> Vec<u64> {
            let ended = |event: &AudioEvent| match event {
                AudioEvent::TrackEnded { generation, .. } => Some(*generation),
                _ => None,
            };
            self.told.iter().filter_map(ended).collect()
        }

        fn left(&self, from_secs: f64, to_secs: f64) -> Vec<f32> {
            let at = |secs: f64| (secs * Self::RATE as f64) as usize * 2;
            let heard = &self.heard[at(from_secs)..at(to_secs)];
            heard.iter().step_by(2).copied().collect()
        }

        /// How often it goes up through zero in a second.
        fn pitch(&self, from_secs: f64, to_secs: f64) -> f64 {
            let heard = self.left(from_secs, to_secs);
            let rises = heard.windows(2).filter(|two| two[0] < 0.0 && two[1] >= 0.0);
            rises.count() as f64 / (to_secs - from_secs)
        }

        /// How loud the quietest and the loudest tenth of a second are.
        fn loudness(&self, from_secs: f64, to_secs: f64) -> (f32, f32) {
            let heard = self.left(from_secs, to_secs);
            let tenths = heard.as_chunks::<{ Self::RATE / 10 }>().0.iter();
            let loud = tenths.map(|tenth| {
                (tenth.iter().map(|sample| sample * sample).sum::<f32>() / tenth.len() as f32)
                    .sqrt()
            });
            loud.fold((f32::MAX, 0.0), |(least, most), loud| {
                (least.min(loud), most.max(loud))
            })
        }

        /// The longest stretch without any sound, in frames.
        fn silence(&self, from_secs: f64, to_secs: f64) -> usize {
            let heard = self.left(from_secs, to_secs);
            let quiet = heard.split(|sample| sample.abs() > 0.01);
            quiet.map(<[f32]>::len).max().unwrap_or(0)
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            for file in &self.files {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    fn near(a: f64, b: f64, by: f64) -> bool {
        (a - b).abs() <= by
    }

    #[test]
    fn the_next_song_follows_without_a_pause() {
        for (rate, speed) in [(48_000, 1.0), (44_100, 1.0), (48_000, 1.5)] {
            let mut bench = Bench::new();
            let first = bench.song(&format!("go-a-{rate}-{speed}"), rate, 1.5, 300.0);
            let second = bench.song(&format!("go-b-{rate}-{speed}"), 44_100, 1.5, 900.0);
            bench.send(AudioCommand::ApplySound(SoundSettings {
                speed,
                keep_pitch: false,
                ..SoundSettings::default()
            }));
            bench.load(1, &first);
            bench.ahead_and_open(2, &second);

            let end = 1.5 / f64::from(speed);
            bench.play(end - 0.1);
            assert!(bench.changes().is_empty(), "it has not been heard yet");
            assert!(near(bench.position(), 1.5 - 0.1 * f64::from(speed), 0.03));
            bench.play(0.3);
            assert_eq!(bench.changes(), [(1, 2)]);
            assert!(near(bench.position(), 0.2 * f64::from(speed), 0.03));
            bench.play(0.3);

            assert!(bench.ended().is_empty());
            assert!(bench.silence(0.0, end + 0.4) < 40, "{rate} at {speed}");
            let pitch = f64::from(speed);
            assert!(near(bench.pitch(0.2, end - 0.1), 300.0 * pitch, 15.0));
            assert!(near(bench.pitch(end + 0.1, end + 0.4), 900.0 * pitch, 15.0));
            // What the window hears of the new song begins after it has been told of it
            let began = |event: &AudioEvent| matches!(event, AudioEvent::NextBegan { .. });
            let at = bench.told.iter().position(began).unwrap();
            let of_next = |event: &AudioEvent| {
                matches!(
                    event,
                    AudioEvent::Progress { generation: 2, .. }
                        | AudioEvent::StateChanged { generation: 2, .. }
                )
            };
            assert!(!bench.told[..at].iter().any(of_next));
            assert!(bench.told[at..].iter().any(of_next));
        }
    }

    #[test]
    fn a_song_ends_as_ever_when_the_next_one_is_not_there() {
        let mut bench = Bench::new();
        let first = bench.song("late-a", 48_000, 0.6, 300.0);
        let second = bench.song("late-b", 48_000, 1.0, 900.0);
        bench.load(1, &first);
        // It opens, but nobody hears of that before the song is over
        bench.ahead(2, &second, 0);
        bench.play(1.0);
        assert_eq!(bench.ended(), [1]);
        assert!(bench.changes().is_empty());
        // The one that was being opened is not opened again
        bench.send(AudioCommand::Stop);
        bench.load(3, &second);
        assert!(bench.worker.next.is_none() && bench.worker.awaited.is_none());
        bench.play(0.5);
        assert!(near(bench.position(), 0.5, 0.03));

        // One that cannot be opened at all
        let missing = AudioSource::LocalFile {
            path: "/nowhere/at/all.wav".into(),
            video_id: "missing".into(),
        };
        bench.ahead_and_open(4, &missing);
        bench.play(1.0);
        assert_eq!(bench.ended(), [1, 3]);
        assert!(bench.changes().is_empty());
        bench.load(5, &missing);
        bench.play(0.1);
        let told = |event: &AudioEvent| matches!(event, AudioEvent::Error { generation: 5, .. });
        assert!(bench.told.iter().any(told));
    }

    #[test]
    fn going_back_just_before_the_change_stays_in_the_song() {
        let mut bench = Bench::new();
        let first = bench.song("back-a", 48_000, 1.5, 300.0);
        let second = bench.song("back-b", 48_000, 1.5, 900.0);
        bench.load(1, &first);
        bench.ahead_and_open(2, &second);
        bench.play(1.4);
        assert!(
            bench.worker.leaving.is_some(),
            "the next one is read by now"
        );
        bench.seek(1, 0.5);
        assert!(near(bench.position(), 0.5, 0.01));
        bench.play(0.8);
        assert!(bench.changes().is_empty());
        assert!(near(bench.pitch(1.5, 2.1), 300.0, 10.0));
        // The next one still follows, from its start
        bench.play(0.4);
        assert_eq!(bench.changes(), [(1, 2)]);
        assert!(near(bench.position(), 0.2, 0.03));
        assert!(bench.silence(1.5, 2.6) < 40);

        // What was meant for the song before does not move the new one
        bench.seek(1, 1.0);
        assert!(near(bench.position(), 0.2, 0.03));
        bench.seek(2, 1.0);
        assert!(near(bench.position(), 1.0, 0.01));
    }

    #[test]
    fn the_next_song_may_begin_further_in() {
        let mut bench = Bench::new();
        let first = bench.song("in-a", 48_000, 1.5, 300.0);
        let second = bench.song("in-b", 48_000, 1.5, 900.0);
        bench.load(1, &first);
        bench.ahead_from(1.0, 2, &second, 0);
        bench.wait_for_loader();
        bench.play(1.4);
        assert!(bench.worker.leaving.is_some());
        // It still does after someone has gone back at the last moment
        bench.seek(1, 1.2);
        bench.play(0.5);
        assert_eq!(bench.changes(), [(1, 2)]);
        assert!(near(bench.position(), 1.2, 0.03));
        assert!(bench.silence(1.5, 1.9) < 40);
        bench.play(0.4);
        assert_eq!(bench.ended(), [2]);
    }

    #[test]
    fn a_loop_or_another_queue_keeps_the_next_song_away() {
        let mut bench = Bench::new();
        let first = bench.song("stay-a", 48_000, 1.5, 300.0);
        let second = bench.song("stay-b", 48_000, 1.5, 900.0);
        let third = bench.song("stay-c", 48_000, 1.5, 1_500.0);
        bench.load(1, &first);
        bench.ahead_and_open(2, &second);
        bench.play(1.4);
        bench.ahead(3, &third, 0);
        assert!(bench.worker.leaving.is_none());
        assert!(near(bench.position(), 1.4, 0.03));
        bench.wait_for_loader();
        bench.play(0.4);
        assert_eq!(bench.changes(), [(1, 3)]);
        assert!(near(bench.pitch(1.55, 1.8), 1_500.0, 20.0));

        bench.ahead_and_open(4, &second);
        bench.send(AudioCommand::SetLoop(Some(LoopBounds {
            a_secs: 0.5,
            b_secs: 1.5,
        })));
        bench.play(4.0);
        assert_eq!(bench.changes(), [(1, 3)]);
        assert!(bench.ended().is_empty());
        assert!((0.45..=1.5).contains(&bench.position()));
    }

    #[test]
    fn the_position_goes_on_after_a_loop_has_gone_back() {
        let mut bench = Bench::new();
        let song = bench.song("wrap", 48_000, 3.0, 300.0);
        bench.load(1, &song);
        bench.send(AudioCommand::SetLoop(Some(LoopBounds {
            a_secs: 0.5,
            b_secs: 1.5,
        })));
        for (after, at) in [(1.3, 1.3), (0.1, 1.4), (0.2, 0.6), (0.6, 1.2), (0.5, 0.7)] {
            bench.play(after);
            assert!(near(bench.position(), at, 0.03), "{}", bench.position());
        }
    }

    #[test]
    fn a_pause_and_a_stop_work_around_the_change() {
        let mut bench = Bench::new();
        let first = bench.song("hold-a", 48_000, 1.0, 300.0);
        let second = bench.song("hold-b", 48_000, 1.0, 900.0);
        bench.load(1, &first);
        bench.ahead_and_open(2, &second);
        bench.play(0.9);
        bench.send(AudioCommand::Pause);
        bench.play(0.5);
        assert!(near(bench.position(), 0.9, 0.03));
        assert!(bench.changes().is_empty());
        bench.send(AudioCommand::Play);
        bench.play(0.3);
        assert_eq!(bench.changes(), [(1, 2)]);

        // The last one plays to its end
        bench.play(1.0);
        assert_eq!(bench.ended(), [2]);

        bench.load(3, &first);
        bench.ahead_and_open(4, &second);
        bench.play(0.9);
        bench.send(AudioCommand::Stop);
        bench.play(0.5);
        assert_eq!(bench.changes(), [(1, 2)]);
        assert!(bench.silence(3.6, 4.1) > 20_000);
    }

    #[test]
    fn a_next_song_that_breaks_is_told_of_after_it_has_begun() {
        let mut bench = Bench::new();
        let first = bench.song("broken-a", 48_000, 1.0, 300.0);
        let second = bench.song("broken-b", 48_000, 1.0, 900.0);
        bench.load(1, &first);
        bench.ahead_and_open(2, &second);
        bench.play(0.9);
        bench.worker.fail_track("it broke".into());
        bench.play(1.0);
        let of_next = bench.told.iter().filter_map(|event| match event {
            AudioEvent::NextBegan { .. } => Some("began"),
            AudioEvent::Error { generation: 2, .. } => Some("broke"),
            AudioEvent::TrackEnded { .. } => Some("ended"),
            _ => None,
        });
        assert_eq!(of_next.collect::<Vec<_>>(), ["began", "broke"]);
    }

    #[test]
    fn a_song_fades_into_the_next_one() {
        let (mut bench, [first, _]) = Bench::fading("fade");
        bench.play(3.9);
        assert!(bench.changes().is_empty() && near(bench.position(), 3.9, 0.03));
        bench.play(0.2);
        assert_eq!(bench.changes(), [(1, 2)]);
        assert!(near(bench.position(), 0.1, 0.03));
        bench.play(2.4);
        assert!(near(bench.position(), 2.5, 0.03));
        assert!(bench.worker.leaving.is_none());
        assert!(bench.ended().is_empty());

        // Each alone, and both together in between, as loud as ever
        assert!(near(bench.pitch(1.0, 3.9), 300.0, 3.0));
        assert!(near(bench.pitch(6.1, 6.5), 900.0, 10.0));
        let (least, most) = bench.loudness(0.1, 6.4);
        let alone = 0.5 / 2.0_f32.sqrt();
        assert!(
            least > alone * 0.93 && most < alone * 1.07,
            "{least} {most}"
        );

        // The next pair, for which it was switched off after the song had been opened
        bench.ahead(3, &first, 2);
        bench.wait_for_loader();
        bench.ahead(3, &first, 0);
        bench.play(3.3);
        assert_eq!(bench.changes(), [(1, 2)]);
        bench.play(0.4);
        assert_eq!(bench.changes(), [(1, 2), (2, 3)]);
        assert!(bench.silence(6.0, 10.2) < 40);
    }

    #[test]
    fn a_fade_lasts_as_long_at_any_speed() {
        let (mut bench, _) = Bench::fading("fast");
        bench.send(AudioCommand::ApplySound(SoundSettings {
            speed: 1.5,
            ..SoundSettings::default()
        }));
        // It takes three seconds of the song, but not more than a third of it
        bench.play((6.0 - 2.0) / 1.5 - 0.1);
        assert!(bench.changes().is_empty());
        bench.play(0.2);
        assert_eq!(bench.changes(), [(1, 2)]);
        bench.play(1.5);
        assert!(bench.worker.leaving.is_none());
        assert!(bench.silence(0.1, 4.2) < 40);

        // What is left of the song is over in less than a second
        let (mut bench, _) = Bench::fading("faster");
        bench.send(AudioCommand::ApplySound(SoundSettings {
            speed: 2.0,
            ..SoundSettings::default()
        }));
        bench.seek(1, 4.5);
        bench.play(0.6);
        assert!(bench.changes().is_empty());
        bench.play(0.3);
        assert_eq!(bench.changes(), [(1, 2)]);
    }

    #[test]
    fn jumping_within_a_fade_leaves_the_last_song_behind() {
        let (mut bench, _) = Bench::fading("jump");
        // The new one is read by then, but not heard yet
        bench.play(3.9);
        assert!(bench.worker.leaving.is_some());
        bench.seek(1, 1.0);
        bench.play(1.0);
        assert!(bench.changes().is_empty() && near(bench.position(), 2.0, 0.03));
        assert!(near(bench.pitch(4.0, 4.9), 300.0, 3.0));

        // Into the last seconds: a shorter fade
        bench.seek(1, 4.5);
        bench.worker.keep_playing();
        assert!(bench.worker.is_between_songs(), "none of it was played");
        bench.play(0.1);
        assert_eq!(bench.changes(), [(1, 2)]);
        bench.play(0.4);
        bench.seek(2, 3.0);
        assert!(bench.worker.leaving.is_none());
        bench.play(1.0);
        assert!(near(bench.pitch(5.5, 6.4), 900.0, 5.0));
        assert!(near(bench.position(), 4.0, 0.03));
    }

    #[test]
    fn a_fade_waits_while_paused_and_ends_with_a_stop() {
        let (mut bench, _) = Bench::fading("halt");
        bench.play(4.5);
        bench.send(AudioCommand::Pause);
        bench.play(1.0);
        assert!(near(bench.position(), 0.5, 0.03));
        bench.send(AudioCommand::Play);
        bench.play(0.5);
        let (least, _) = bench.loudness(5.6, 6.0);
        assert!(least > 0.3);
        assert!(bench.worker.leaving.is_some());
        bench.send(AudioCommand::Stop);
        bench.play(0.5);
        assert!(bench.silence(6.0, 6.5) > 20_000);
    }

    #[test]
    fn a_late_or_a_short_song_fades_for_less_time() {
        let (mut bench, [first, second]) = Bench::fading("late-fade");
        bench.load(1, &first);
        bench.play(4.4);
        bench.ahead(2, &second, 2);
        bench.wait_for_loader();
        bench.play(0.6);
        assert_eq!(bench.changes(), [(1, 2)]);
        assert!(near(bench.position(), 0.25, 0.05));

        let short = bench.song("short", 48_000, 3.6, 600.0);
        bench.ahead(3, &short, 12);
        bench.wait_for_loader();
        bench.play(6.0 - 0.25 - 1.3);
        assert_eq!(bench.changes(), [(1, 2)]);
        bench.play(0.2);
        assert_eq!(bench.changes(), [(1, 2), (2, 3)]);
    }

    /// A song of `secs` seconds of which a third is sent at once, and the rest when that is asked for.
    fn slow_song(name: &str, secs: f32) -> (AudioSource, Sender<()>) {
        let path = write_test_wav(name, 48_000, secs, 300.0);
        let song = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let source = AudioSource::RemoteUrl {
            url: format!("http://{}/song", listener.local_addr().unwrap()),
            headers: Vec::new(),
            content_length: Some(song.len() as u64),
            ext_hint: Some("wav".into()),
            video_id: name.into(),
        };
        let (rest, wanted) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = std::io::Read::read(&mut stream, &mut [0; 2048]);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", song.len());
            let (first, last) = song.split_at(song.len() / 3);
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(first);
            if wanted.recv().is_ok() {
                let _ = stream.write_all(last);
            }
        });
        (source, rest)
    }

    #[test]
    fn a_song_plays_while_the_rest_of_it_is_loaded() {
        let (song, rest) = slow_song("streamed", 6.0);
        let mut bench = Bench::new();
        bench.load(1, &song);
        bench.play(1.0);
        assert!(near(bench.position(), 1.0, 0.03));
        assert!(bench.silence(0.0, 1.0) < 40);

        // Into what is not there yet: nothing waits for that but the song
        bench.seek(1, 4.0);
        assert!(near(bench.position(), 4.0, 0.01));
        bench.play(0.5);
        assert!(bench.is_waiting());
        bench.send(AudioCommand::Pause);
        bench.seek(1, 5.0);
        rest.send(()).unwrap();
        bench.wait_for_rest();
        assert_eq!(bench.worker.state, PlaybackState::Paused);
        assert!(near(bench.position(), 5.0, 0.01));
        bench.send(AudioCommand::Play);
        bench.play(1.2);
        assert!(!bench.is_waiting());
        assert_eq!(bench.ended(), [1]);
        // And now that it is there
        bench.seek(1, 3.0);
        assert!(near(bench.position(), 3.0, 0.01));
    }

    #[test]
    fn a_song_that_waits_for_the_rest_can_go_back_to_what_is_there() {
        let (song, _rest) = slow_song("going-back", 6.0);
        let mut bench = Bench::new();
        bench.load(1, &song);
        bench.play(3.0);
        assert!(bench.is_waiting());
        bench.seek(1, 0.5);
        bench.play(0.5);
        assert!(!bench.is_waiting());
        assert!(near(bench.position(), 1.0, 0.03));
    }

    #[test]
    fn a_start_that_is_not_loaded_yet_is_waited_for() {
        use PlaybackState::{Buffering, Loading, Playing};
        let (song, rest) = slow_song("further-in", 6.0);
        let mut bench = Bench::new();
        bench.send(load(1, &song, 4.0));
        bench.send(AudioCommand::Play);
        bench.wait_for_loader();
        bench.play(0.5);
        assert_eq!(bench.states(), [Loading, Buffering]);
        assert!(near(bench.position(), 4.0, 0.01));
        rest.send(()).unwrap();
        bench.wait_for_rest();
        bench.send(AudioCommand::Play);
        bench.play(1.0);
        assert_eq!(bench.states(), [Loading, Buffering, Playing]);
        assert!(near(bench.position(), 5.0, 0.03));
    }

    #[test]
    fn the_next_song_is_loaded_after_the_one_that_plays() {
        let mut bench = Bench::new();
        let (song, rest) = slow_song("first-in-line", 6.0);
        let (second, _) = slow_song("second-in-line", 6.0);
        let is_opening = |bench: &Bench| bench.worker.next.as_ref().unwrap().seq.is_some();
        bench.load(1, &song);
        bench.ahead(2, &second, 0);
        bench.play(1.0);
        assert!(!is_opening(&bench));
        // One that is on this computer takes nothing away from it
        let here = bench.song("here", 48_000, 1.0, 440.0);
        bench.ahead_and_open(3, &here);
        bench.ahead(2, &second, 0);
        rest.send(()).unwrap();
        let watch = bench.worker.track.as_ref().unwrap().opened.watch.clone();
        while !watch.as_ref().unwrap().is_done() {
            thread::sleep(Duration::from_millis(2));
        }
        bench.play(0.1);
        assert!(is_opening(&bench));
        bench.wait_for_loader();
        assert!(bench.worker.next.as_ref().unwrap().is_ready());
    }

    #[test]
    fn a_song_that_was_to_come_next_plays_at_once_when_picked() {
        let mut bench = Bench::new();
        let (song, _rest) = slow_song("skipped", 6.0);
        let (second, _) = slow_song("picked", 6.0);
        bench.load(1, &song);
        bench.ahead(2, &second, 0);
        bench.load(2, &second);
        bench.play(0.5);
        assert!(near(bench.position(), 0.5, 0.03));
    }
}

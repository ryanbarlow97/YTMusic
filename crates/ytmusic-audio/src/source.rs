use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, HeaderName, HeaderValue, RANGE};
use symphonia_core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia_core::codecs::registry::CodecRegistry;
use symphonia_core::common::Tier;
use symphonia_core::formats::probe::Hint;
use symphonia_core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia_core::io::{MediaSource, MediaSourceStream};
use symphonia_core::meta::MetadataOptions;
use symphonia_core::packet::Packet;
use symphonia_core::units::{Duration as Ticks, TimeBase, Timestamp};
use symphonia_opus::OpusDecoder;
use thiserror::Error;
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};
use tokio::sync::mpsc;

use crate::types::AudioSource;

/// Tracks up to 24 MiB (virtually every song) stream over ONE single HTTP GET into an
/// in-memory seekable buffer in the background so playback never stalls on chunk boundaries
/// and never triggers YouTube GVS mid-track HTTP 403 rate-limits from repeated Range requests.
const PROGRESSIVE_MAX_BYTES: u64 = 24 * 1024 * 1024;

/// Initial bytes buffered before returning from `open()` so container probing & playback
/// begin immediately while the rest of the track downloads in the background (~0.3-0.6s).
const PROGRESSIVE_PREBUFFER_BYTES: usize = 64 * 1024;

/// Chunk size for very large (>24 MiB) streams such as multi-hour podcasts (4 MiB).
const HTTP_CHUNK_SIZE: u64 = 4 * 1024 * 1024;

/// Number of 4 MiB blocks retained in the large-file LRU cache (8 × 4 MiB = 32 MiB).
const HTTP_CACHE_CAPACITY: usize = 8;

/// Errors produced while opening, probing, or decoding an audio source.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("http status {status} while fetching audio stream")]
    HttpStatus { status: u16 },
    #[error("media decode error: {0}")]
    Symphonia(#[from] symphonia_core::errors::Error),
    #[error("no playable audio track found in container")]
    NoAudioTrack,
    #[error("audio device error: {0}")]
    Device(String),
    #[error("{0}")]
    Other(String),
}

/// Shared background Tokio runtime dedicated to async HTTP Range I/O and optional video tasks.
pub(crate) fn io_runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ytmusic-audio-io")
            .enable_all()
            .build()
            .expect("failed to create ytmusic-audio I/O runtime")
    })
}

/// Runs an async future synchronously without panicking even if called on a Tokio worker thread.
fn run_io_blocking<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        io_runtime().spawn(async move {
            let res = fut.await;
            let _ = tx.send(res);
        });
        rx.recv().expect("audio I/O worker dropped response")
    } else {
        io_runtime().block_on(fut)
    }
}

fn shared_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .pool_max_idle_per_host(4)
            .build()
            .expect("failed to build reqwest client for audio streaming")
    })
}

/// Builds a `CodecRegistry` with all enabled Symphonia codecs plus pure-Rust `symphonia-opus`.
pub fn register_codecs() -> CodecRegistry {
    let mut registry = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut registry);
    registry.register_audio_decoder_at_tier::<OpusDecoder>(Tier::Fallback);
    registry
}

fn shared_codecs() -> &'static CodecRegistry {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    CODECS.get_or_init(register_codecs)
}

#[derive(Debug, Clone)]
struct CachedChunk {
    index: u64,
    data: Vec<u8>,
    last_used: u64,
}

struct ProgressiveBuf {
    data: Vec<u8>,
    total_len: Option<u64>,
    eof: bool,
    error: Option<String>,
    given_up: bool,
}

impl ProgressiveBuf {
    /// As much as is read in one go.
    const AHEAD: u64 = 64 * 1024;

    /// How far the bytes of a song may lie behind its time, as a share of it. It was 3.5% at most in those that
    /// were measured.
    const SPREAD: f64 = 0.05;

    /// Whether it can be read from there without waiting.
    fn has(&self, pos: u64) -> bool {
        self.eof || self.data.len() as u64 >= pos.saturating_add(Self::AHEAD)
    }

    /// The same for a place in the song, as a share of it. This is a guess, and rather says no.
    fn has_share(&self, share: f64) -> bool {
        let share = share + share.min(Self::SPREAD);
        let pos = self.total_len.map(|total| (total as f64 * share) as u64);
        pos.map_or(self.eof, |pos| self.has(pos))
    }

    fn fail(&mut self, reason: String) {
        self.error = Some(reason);
        self.eof = true;
    }
}

/// Keeps an eye on a song that is still loading.
#[derive(Clone)]
pub struct StreamWatch {
    shared: Arc<(Mutex<ProgressiveBuf>, Condvar)>,
    pos: Arc<AtomicU64>,
}

impl StreamWatch {
    fn buf(&self) -> std::sync::MutexGuard<'_, ProgressiveBuf> {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the next piece can be read without waiting for it.
    pub fn is_ready(&self) -> bool {
        self.buf().has(self.pos.load(Ordering::Acquire))
    }

    /// Whether all of it is loaded, or nothing more will be.
    pub(crate) fn is_done(&self) -> bool {
        self.buf().eof
    }

    fn wait_until_ready(&self) {
        let pos = self.pos.load(Ordering::Acquire);
        let mut buf = self.buf();
        while !buf.has(pos) {
            buf = self.shared.1.wait(buf).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Ends a wait for data, because nobody wants the song any more.
    pub fn give_up(&self) {
        let mut buf = self.buf();
        buf.given_up = true;
        if !buf.eof {
            buf.fail("not wanted any more".into());
        }
        self.shared.1.notify_all();
    }

    pub fn is_given_up(&self) -> bool {
        self.buf().given_up
    }
}

struct ProgressiveStream {
    shared: Arc<(Mutex<ProgressiveBuf>, Condvar)>,
    cancelled: Arc<AtomicBool>,
    /// Where it was read last.
    pos: Arc<AtomicU64>,
}

impl Drop for ProgressiveStream {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl ProgressiveStream {
    fn byte_len(&self) -> Option<u64> {
        let (lock, _) = &*self.shared;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .total_len
            .or_else(|| guard.eof.then_some(guard.data.len() as u64))
    }

    fn read_at(&self, pos: u64, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        let target_pos = usize::try_from(pos)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "read offset overflow"))?;
        self.pos.store(pos, Ordering::Release);

        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        while target_pos >= guard.data.len() && !guard.eof && guard.error.is_none() {
            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }

        if target_pos < guard.data.len() {
            let avail = guard.data.len() - target_pos;
            let n = avail.min(dst.len());
            dst[..n].copy_from_slice(&guard.data[target_pos..target_pos + n]);
            self.pos.store(pos + n as u64, Ordering::Release);
            return Ok(n);
        }

        if let Some(err) = &guard.error {
            return Err(io::Error::other(err.clone()));
        }
        Ok(0)
    }

    fn wait_total_len(&self) -> io::Result<u64> {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(total) = guard.total_len {
            return Ok(total);
        }
        while !guard.eof && guard.error.is_none() {
            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        if let Some(err) = &guard.error
            && guard.data.is_empty()
        {
            return Err(io::Error::other(err.clone()));
        }
        Ok(guard.data.len() as u64)
    }
}

struct PrefetchSlot {
    index: u64,
    data: Option<Vec<u8>>,
    total_len: Option<u64>,
    done: bool,
}

enum SourceMode {
    /// Single-connection progressive in-memory buffer for typical tracks (`<= 24 MiB`).
    /// Eliminates chunk-boundary decode stalls and YouTube mid-track 403 Range throttles.
    Progressive(ProgressiveStream),
    /// Large-file 4 MiB Range LRU cache with background next-chunk prefetch (`> 24 MiB`).
    Chunked {
        client: reqwest::Client,
        url: String,
        headers: HeaderMap,
        total_len: Option<u64>,
        chunk_size: u64,
        cache: Vec<CachedChunk>,
        lru_clock: u64,
        prefetch: Option<Arc<(Mutex<PrefetchSlot>, Condvar)>>,
    },
}

/// Seekable HTTP `MediaSource` backed by a single-connection progressive in-memory stream for
/// typical songs (`<= 24 MiB`) and a background-prefetched 4 MiB Range LRU cache for very large
/// streams (such as multi-hour podcasts).
pub struct HttpRangeMediaSource {
    pos: u64,
    mode: SourceMode,
}

impl HttpRangeMediaSource {
    fn watch(&self) -> Option<StreamWatch> {
        match &self.mode {
            SourceMode::Progressive(stream) => Some(StreamWatch {
                shared: Arc::clone(&stream.shared),
                pos: Arc::clone(&stream.pos),
            }),
            SourceMode::Chunked { .. } => None,
        }
    }

    /// Opens a remote HTTP/HTTPS audio stream. Tracks up to 24 MiB stream continuously over a
    /// single HTTP GET into RAM so seeking is instant and playback never stutters or hits
    /// repeated-Range 403 throttles; larger streams use background-prefetched 4 MiB Range chunks.
    pub fn open(
        url: String,
        headers: &[(String, String)],
        content_length: Option<u64>,
    ) -> Result<Self, AudioError> {
        let client = shared_http_client().clone();
        let header_map = build_header_map(headers);

        if let Some(len) = content_length
            && len > PROGRESSIVE_MAX_BYTES
        {
            return Self::open_chunked_with_size(
                client,
                url,
                header_map,
                content_length,
                HTTP_CHUNK_SIZE,
            );
        }

        Self::open_progressive(client, url, header_map, content_length)
    }

    fn open_progressive(
        client: reqwest::Client,
        url: String,
        header_map: HeaderMap,
        content_length_hint: Option<u64>,
    ) -> Result<Self, AudioError> {
        enum OpenOutcome {
            Ready(ProgressiveStream),
            TooLarge(Option<u64>),
        }

        let client_clone = client.clone();
        let url_clone = url.clone();
        let retry_headers = header_map.clone();
        let mut headers_clone = header_map.clone();
        // Send an explicit Range covering the entire track (`bytes=0-{len-1}` or `bytes=0-`).
        // YouTube's GVS CDN throttles un-ranged requests to ~30 KB/s (or 403s on VISIONOS/IOS),
        // whereas a single full-track Range request streams at full line speed (~7+ MB/s) over
        // one TCP connection; servers that ignore Range simply reply `200 OK`.
        let range_val = match content_length_hint {
            Some(len) if len > 0 => format!("bytes=0-{}", len - 1),
            _ => "bytes=0-".to_string(),
        };
        if let Ok(val) = HeaderValue::from_str(&range_val) {
            headers_clone.insert(RANGE, val);
        }
        headers_clone.insert(
            reqwest::header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );

        let outcome = run_io_blocking(async move {
            let mut resp = tokio::time::timeout(
                Duration::from_secs(20),
                client_clone
                    .get(&url_clone)
                    .headers(headers_clone.clone())
                    .send(),
            )
            .await
            .map_err(|_| AudioError::Other("timed out connecting to audio stream".into()))??;

            // Retry once after a short delay if YouTube's `available_at` warmup window
            // had slight clock skew and briefly returned 403 on initial connect.
            if resp.status() == StatusCode::FORBIDDEN {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                resp = tokio::time::timeout(
                    Duration::from_secs(20),
                    client_clone.get(&url_clone).headers(headers_clone).send(),
                )
                .await
                .map_err(|_| AudioError::Other("timed out connecting to audio stream".into()))??;
            }

            let status = resp.status();
            if !status.is_success() {
                return Err(AudioError::HttpStatus {
                    status: status.as_u16(),
                });
            }

            let total_len = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total)
                .or_else(|| {
                    resp.headers()
                        .get(CONTENT_LENGTH)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                })
                .or(content_length_hint);

            if let Some(len) = total_len
                && len > PROGRESSIVE_MAX_BYTES
            {
                return Ok(OpenOutcome::TooLarge(Some(len)));
            }

            let mut byte_stream = resp.bytes_stream();
            let initial_cap = total_len
                .and_then(|n| usize::try_from(n).ok())
                .map(|n| n.min(PROGRESSIVE_MAX_BYTES as usize))
                .unwrap_or(PROGRESSIVE_PREBUFFER_BYTES * 2);
            let mut initial_data = Vec::with_capacity(initial_cap);
            let mut reached_eof = false;

            while initial_data.len() < PROGRESSIVE_PREBUFFER_BYTES {
                match tokio::time::timeout(Duration::from_secs(20), byte_stream.next()).await {
                    Ok(Some(Ok(chunk))) => {
                        initial_data.extend_from_slice(&chunk);
                    }
                    Ok(Some(Err(err))) => {
                        return Err(AudioError::Http(err));
                    }
                    Ok(None) => {
                        reached_eof = true;
                        break;
                    }
                    Err(_) => {
                        return Err(AudioError::Other(
                            "timed out reading initial audio bytes".into(),
                        ));
                    }
                }
            }

            let final_total = if reached_eof {
                Some(initial_data.len() as u64)
            } else {
                total_len
            };

            let shared = Arc::new((
                Mutex::new(ProgressiveBuf {
                    data: initial_data,
                    total_len: final_total,
                    eof: reached_eof,
                    error: None,
                    given_up: false,
                }),
                Condvar::new(),
            ));
            let cancelled = Arc::new(AtomicBool::new(false));

            if !reached_eof {
                tokio::spawn(load_rest(
                    byte_stream,
                    Arc::clone(&shared),
                    Arc::clone(&cancelled),
                    move |from| {
                        let range = match total_len {
                            Some(len) => format!("bytes={from}-{}", len.saturating_sub(1)),
                            None => format!("bytes={from}-"),
                        };
                        client_clone
                            .get(&url_clone)
                            .headers(retry_headers.clone())
                            .header(RANGE, range)
                    },
                ));
            }

            Ok(OpenOutcome::Ready(ProgressiveStream {
                shared,
                cancelled,
                pos: Arc::new(AtomicU64::new(0)),
            }))
        })?;

        match outcome {
            OpenOutcome::Ready(stream) => Ok(Self {
                pos: 0,
                mode: SourceMode::Progressive(stream),
            }),
            OpenOutcome::TooLarge(len) => {
                Self::open_chunked_with_size(client, url, header_map, len, HTTP_CHUNK_SIZE)
            }
        }
    }

    fn open_chunked_with_size(
        client: reqwest::Client,
        url: String,
        header_map: HeaderMap,
        content_length: Option<u64>,
        chunk_size: u64,
    ) -> Result<Self, AudioError> {
        let initial_end = match content_length {
            Some(len) if len > 0 => (len - 1).min(chunk_size - 1),
            _ => chunk_size - 1,
        };
        let range_header = format!("bytes=0-{initial_end}");

        let client_clone = client.clone();
        let url_clone = url.clone();
        let headers_clone = header_map.clone();

        let (first_chunk, total_len) = run_io_blocking(async move {
            let mut resp = tokio::time::timeout(
                Duration::from_secs(25),
                client_clone
                    .get(&url_clone)
                    .headers(headers_clone.clone())
                    .header(RANGE, range_header.clone())
                    .send(),
            )
            .await
            .map_err(|_| AudioError::Other("timed out fetching audio chunk".into()))??;

            if resp.status() == StatusCode::FORBIDDEN {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                resp = tokio::time::timeout(
                    Duration::from_secs(25),
                    client_clone
                        .get(&url_clone)
                        .headers(headers_clone)
                        .header(RANGE, range_header)
                        .send(),
                )
                .await
                .map_err(|_| AudioError::Other("timed out fetching audio chunk".into()))??;
            }

            let status = resp.status();
            if status == StatusCode::PARTIAL_CONTENT {
                let parsed_total = resp
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_range_total)
                    .or(content_length);
                let bytes = resp.bytes().await?.to_vec();
                let total_len = parsed_total.or(if (bytes.len() as u64) < chunk_size {
                    Some(bytes.len() as u64)
                } else {
                    None
                });
                Ok((bytes, total_len))
            } else if status.is_success() {
                let bytes = resp.bytes().await?.to_vec();
                let len = Some(bytes.len() as u64);
                Ok((bytes, len))
            } else {
                Err(AudioError::HttpStatus {
                    status: status.as_u16(),
                })
            }
        })?;

        let mut cache = Vec::with_capacity(HTTP_CACHE_CAPACITY);
        cache.push(CachedChunk {
            index: 0,
            data: first_chunk,
            last_used: 1,
        });

        Ok(Self {
            pos: 0,
            mode: SourceMode::Chunked {
                client,
                url,
                headers: header_map,
                total_len,
                chunk_size,
                cache,
                lru_clock: 1,
                prefetch: None,
            },
        })
    }
}

/// Loads the rest of a song. When the connection breaks it goes on from there, for as long as that may help.
async fn load_rest<S, B>(
    mut stream: S,
    shared: Arc<(Mutex<ProgressiveBuf>, Condvar)>,
    cancelled: Arc<AtomicBool>,
    ask_from: impl Fn(u64) -> reqwest::RequestBuilder,
) where
    S: futures_util::Stream<Item = reqwest::Result<B>> + Unpin,
    B: AsRef<[u8]>,
{
    const WAITS: [u64; 7] = [0, 1, 2, 5, 10, 20, 30];
    let (lock, cvar) = &*shared;
    let buf = || lock.lock().unwrap_or_else(|e| e.into_inner());

    let mut trouble = loop {
        match tokio::time::timeout(Duration::from_secs(30), stream.next()).await {
            _ if cancelled.load(Ordering::Acquire) => return,
            Ok(Some(Ok(chunk))) => {
                buf().data.extend_from_slice(chunk.as_ref());
                cvar.notify_all();
            }
            Ok(Some(Err(err))) => break err.to_string(),
            Err(_) => break "timed out streaming audio data".to_owned(),
            Ok(None) => {
                let mut buf = buf();
                let len = buf.data.len() as u64;
                if buf.total_len.is_some_and(|total| len < total) {
                    break "the connection was closed too early".to_owned();
                }
                buf.total_len = Some(len);
                buf.eof = true;
                cvar.notify_all();
                return;
            }
        }
    };

    let mut tries = 0;
    while let Some(wait) = WAITS.get(tries) {
        tries += 1;
        tokio::time::sleep(Duration::from_secs(*wait)).await;
        if cancelled.load(Ordering::Acquire) || buf().eof {
            return;
        }
        let from = buf().data.len() as u64;
        let answer = tokio::time::timeout(Duration::from_secs(12), ask_from(from).send()).await;
        let mut resp = match answer {
            Ok(Ok(resp)) if resp.status() == StatusCode::PARTIAL_CONTENT => resp,
            // The address does not work any more
            Ok(Ok(resp)) => {
                trouble = format!("http status {}", resp.status());
                break;
            }
            Ok(Err(err)) => {
                trouble = err.to_string();
                continue;
            }
            Err(_) => continue,
        };
        loop {
            match tokio::time::timeout(Duration::from_secs(30), resp.chunk()).await {
                _ if cancelled.load(Ordering::Acquire) => return,
                Ok(Ok(Some(chunk))) => {
                    tries = 0;
                    buf().data.extend_from_slice(&chunk);
                    cvar.notify_all();
                }
                Ok(Ok(None)) => {
                    let mut buf = buf();
                    let len = buf.data.len() as u64;
                    if buf.total_len.is_none_or(|total| len >= total) {
                        buf.total_len = Some(len);
                        buf.eof = true;
                        cvar.notify_all();
                        return;
                    }
                    break;
                }
                Ok(Err(err)) => {
                    trouble = err.to_string();
                    break;
                }
                Err(_) => break,
            }
        }
    }
    buf().fail(trouble);
    cvar.notify_all();
}

fn build_header_map(headers: &[(String, String)]) -> HeaderMap {
    let mut header_map = HeaderMap::new();
    for (name, val) in headers {
        if let (Ok(h_name), Ok(h_val)) = (
            HeaderName::from_bytes(name.trim().as_bytes()),
            HeaderValue::from_str(val.trim()),
        ) {
            header_map.insert(h_name, h_val);
        }
    }
    if !header_map.contains_key(reqwest::header::ACCEPT_ENCODING) {
        header_map.insert(
            reqwest::header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
    }
    header_map
}

async fn fetch_range_chunk_async(
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    start: u64,
    end: u64,
    chunk_size: u64,
) -> io::Result<(Vec<u8>, Option<u64>)> {
    let range_val = format!("bytes={start}-{end}");
    let mut resp = tokio::time::timeout(
        Duration::from_secs(25),
        client
            .get(&url)
            .headers(headers.clone())
            .header(RANGE, range_val.clone())
            .send(),
    )
    .await
    .map_err(|_| io::Error::other("HTTP range request timed out"))?
    .map_err(io::Error::other)?;

    if resp.status() == StatusCode::FORBIDDEN {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        resp = tokio::time::timeout(
            Duration::from_secs(25),
            client
                .get(&url)
                .headers(headers)
                .header(RANGE, range_val)
                .send(),
        )
        .await
        .map_err(|_| io::Error::other("HTTP range request timed out"))?
        .map_err(io::Error::other)?;
    }

    let status = resp.status();
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return Ok((Vec::new(), None));
    }
    if status != StatusCode::PARTIAL_CONTENT && !status.is_success() {
        return Err(io::Error::other(format!(
            "HTTP range request failed with status {status}"
        )));
    }

    let total = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range_total);
    let raw = resp.bytes().await.map_err(io::Error::other)?.to_vec();
    let data = if status == StatusCode::OK && start > 0 {
        let s = start as usize;
        if s < raw.len() {
            let slice_end = (s + chunk_size as usize).min(raw.len());
            raw[s..slice_end].to_vec()
        } else {
            Vec::new()
        }
    } else {
        raw
    };
    Ok((data, total))
}

#[allow(clippy::too_many_arguments)]
fn fetch_or_get_chunk<'a>(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    total_len: &mut Option<u64>,
    chunk_size: u64,
    cache: &'a mut Vec<CachedChunk>,
    lru_clock: &mut u64,
    prefetch: &mut Option<Arc<(Mutex<PrefetchSlot>, Condvar)>>,
    chunk_index: u64,
    offset_in_chunk: usize,
) -> io::Result<&'a [u8]> {
    *lru_clock = lru_clock.wrapping_add(1);
    let clock = *lru_clock;

    // Trigger non-blocking background prefetch of the next chunk once past midpoint of current chunk.
    let next_index = chunk_index + 1;
    let should_prefetch_next = (offset_in_chunk as u64) >= chunk_size / 2
        && total_len.is_none_or(|t| next_index * chunk_size < t)
        && !cache.iter().any(|c| c.index == next_index)
        && !prefetch.as_ref().is_some_and(|slot| {
            let (lock, _) = &**slot;
            lock.lock().is_ok_and(|g| g.index == next_index)
        });
    if should_prefetch_next {
        let start = next_index * chunk_size;
        let mut end = start + chunk_size - 1;
        if let Some(total) = *total_len
            && total > 0
        {
            end = end.min(total - 1);
        }
        let slot = Arc::new((
            Mutex::new(PrefetchSlot {
                index: next_index,
                data: None,
                total_len: None,
                done: false,
            }),
            Condvar::new(),
        ));
        let slot_bg = Arc::clone(&slot);
        let c = client.clone();
        let u = url.to_owned();
        let h = headers.clone();
        io_runtime().spawn(async move {
            let res = fetch_range_chunk_async(c, u, h, start, end, chunk_size).await;
            let (lock, cvar) = &*slot_bg;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok((data, discovered_total)) = res {
                guard.data = Some(data);
                guard.total_len = discovered_total;
            }
            guard.done = true;
            cvar.notify_all();
        });
        *prefetch = Some(slot);
    }

    if let Some(pos) = cache.iter().position(|c| c.index == chunk_index) {
        cache[pos].last_used = clock;
        return Ok(&cache[pos].data);
    }

    let start = chunk_index * chunk_size;
    if let Some(total) = *total_len
        && start >= total
    {
        return Ok(&[]);
    }

    // Consume matching background prefetch if already in-flight or completed.
    if let Some(slot) = prefetch.take() {
        let (lock, cvar) = &*slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if guard.index == chunk_index {
            while !guard.done {
                guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            if let Some(data) = guard.data.take() {
                if let Some(total) = guard.total_len {
                    *total_len = Some(total);
                }
                insert_cached_chunk(cache, chunk_index, data, clock);
                let last = cache.len() - 1;
                return Ok(&cache[last].data);
            }
        } else {
            drop(guard);
            *prefetch = Some(slot);
        }
    }

    let mut end = start + chunk_size - 1;
    if let Some(total) = *total_len
        && total > 0
    {
        end = end.min(total - 1);
    }

    let mut last_err: Option<io::Error> = None;
    for attempt in 0..2 {
        let c = client.clone();
        let u = url.to_owned();
        let h = headers.clone();
        let fetched = run_io_blocking(async move {
            fetch_range_chunk_async(c, u, h, start, end, chunk_size).await
        });

        match fetched {
            Ok((data, discovered_total)) => {
                if let Some(total) = discovered_total {
                    *total_len = Some(total);
                } else if (data.len() as u64) < (end - start + 1) && total_len.is_none() {
                    *total_len = Some(start + data.len() as u64);
                }
                insert_cached_chunk(cache, chunk_index, data, clock);
                let last = cache.len() - 1;
                return Ok(&cache[last].data);
            }
            Err(err) => {
                last_err = Some(err);
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(80));
                }
            }
        }
    }

    Err(last_err.unwrap_or_else(|| io::Error::other("HTTP range fetch failed")))
}

fn insert_cached_chunk(cache: &mut Vec<CachedChunk>, index: u64, data: Vec<u8>, clock: u64) {
    if cache.len() >= HTTP_CACHE_CAPACITY
        && let Some((evict_idx, _)) = cache.iter().enumerate().min_by_key(|(_, c)| c.last_used)
    {
        cache.swap_remove(evict_idx);
    }
    cache.push(CachedChunk {
        index,
        data,
        last_used: clock,
    });
}

fn parse_content_range_total(header_value: &str) -> Option<u64> {
    let (_, total_part) = header_value.rsplit_once('/')?;
    let trimmed = total_part.trim();
    if trimmed == "*" {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

impl Read for HttpRangeMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        match &mut self.mode {
            SourceMode::Progressive(stream) => {
                let n = stream.read_at(self.pos, buf)?;
                self.pos += n as u64;
                Ok(n)
            }
            SourceMode::Chunked {
                client,
                url,
                headers,
                total_len,
                chunk_size,
                cache,
                lru_clock,
                prefetch,
            } => {
                if let Some(total) = *total_len
                    && self.pos >= total
                {
                    return Ok(0);
                }

                let chunk_index = self.pos / *chunk_size;
                let offset_in_chunk = (self.pos % *chunk_size) as usize;
                let chunk = fetch_or_get_chunk(
                    client,
                    url,
                    headers,
                    total_len,
                    *chunk_size,
                    cache,
                    lru_clock,
                    prefetch,
                    chunk_index,
                    offset_in_chunk,
                )?;
                if offset_in_chunk >= chunk.len() {
                    return Ok(0);
                }

                let available = chunk.len() - offset_in_chunk;
                let to_copy = available.min(buf.len());
                buf[..to_copy].copy_from_slice(&chunk[offset_in_chunk..offset_in_chunk + to_copy]);
                self.pos += to_copy as u64;
                Ok(to_copy)
            }
        }
    }
}

impl Seek for HttpRangeMediaSource {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let target: i128 = match style {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
            SeekFrom::End(delta) => {
                let total = match &self.mode {
                    SourceMode::Progressive(stream) => stream.wait_total_len()?,
                    SourceMode::Chunked { total_len, .. } => total_len.ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            "cannot seek from end without known content length",
                        )
                    })?,
                };
                total as i128 + delta as i128
            }
        };

        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative position",
            ));
        }

        self.pos = target as u64;
        Ok(self.pos)
    }
}

impl MediaSource for HttpRangeMediaSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        match &self.mode {
            SourceMode::Progressive(stream) => stream.byte_len(),
            SourceMode::Chunked { total_len, .. } => *total_len,
        }
    }
}

/// Strips one or more leading ID3v2 tags from an HLS ADTS AAC segment so Symphonia's
/// `AdtsReader` receives a clean, continuous raw ADTS frame stream across segment boundaries.
fn strip_leading_id3v2(mut bytes: &[u8]) -> &[u8] {
    while bytes.len() >= 10 && &bytes[..3] == b"ID3" {
        let size = (((bytes[6] & 0x7f) as usize) << 21)
            | (((bytes[7] & 0x7f) as usize) << 14)
            | (((bytes[8] & 0x7f) as usize) << 7)
            | ((bytes[9] & 0x7f) as usize);
        let footer = if (bytes[5] & 0x10) != 0 { 10 } else { 0 };
        let total = 10usize.saturating_add(size).saturating_add(footer);
        if total > bytes.len() {
            break;
        }
        bytes = &bytes[total..];
    }
    bytes
}

fn is_hls_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains(".m3u8")
        || lower.contains("/api/manifest/hls_")
        || lower.contains("manifest.googlevideo.com")
}

fn resolve_hls_url(base: &str, uri: &str) -> String {
    let trimmed = uri.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    reqwest::Url::parse(base)
        .ok()
        .and_then(|b| b.join(trimmed).ok())
        .map(|u| u.to_string())
        .unwrap_or_else(|| trimmed.to_string())
}

/// Selects the best audio media playlist URI from an HLS Master Playlist (`#EXT-X-MEDIA` / `#EXT-X-STREAM-INF`).
fn select_hls_master_audio_uri(master_text: &str, master_url: &str) -> Option<String> {
    let mut best_audio: Option<(u8, String)> = None;
    for line in master_text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#EXT-X-MEDIA:") || !trimmed.contains("TYPE=AUDIO") {
            continue;
        }
        let Some(uri_start) = trimmed.find("URI=\"") else {
            continue;
        };
        let rest = &trimmed[uri_start + 5..];
        let Some(uri_end) = rest.find('"') else {
            continue;
        };
        let uri = resolve_hls_url(master_url, &rest[..uri_end]);
        let score = u8::from(uri.contains("/itag/234/")) * 4
            + u8::from(trimmed.contains("DEFAULT=YES")) * 2
            + u8::from(trimmed.contains("AUTOSELECT=YES"));
        if best_audio.as_ref().is_none_or(|(s, _)| score > *s) {
            best_audio = Some((score, uri));
        }
    }
    if let Some((_, uri)) = best_audio {
        return Some(uri);
    }

    // Fallback: pick first variant stream if master playlist has only `#EXT-X-STREAM-INF` entries.
    let mut expect_uri = false;
    for line in master_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#EXT-X-STREAM-INF:") {
            expect_uri = true;
        } else if expect_uri && !trimmed.is_empty() && !trimmed.starts_with('#') {
            return Some(resolve_hls_url(master_url, trimmed));
        }
    }
    None
}

struct ParsedMediaPlaylist {
    segments: Vec<String>,
    target_duration_secs: u64,
    media_sequence: Option<u64>,
    is_vod: bool,
}

fn parse_hls_media_playlist(text: &str, playlist_url: &str) -> ParsedMediaPlaylist {
    let mut segments = Vec::new();
    let mut target_duration_secs = 5u64;
    let mut media_sequence = None;
    let mut is_vod = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            if let Ok(secs) = rest.trim().parse::<u64>() {
                target_duration_secs = secs.clamp(1, 30);
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            if let Ok(seq) = rest.trim().parse::<u64>() {
                media_sequence = Some(seq);
            }
        } else if line == "#EXT-X-ENDLIST" {
            is_vod = true;
        } else if !line.starts_with('#') {
            segments.push(resolve_hls_url(playlist_url, line));
        }
    }

    ParsedMediaPlaylist {
        segments,
        target_duration_secs,
        media_sequence,
        is_vod,
    }
}

/// Pure-Rust continuous HLS audio `MediaSource` (supporting 24/7 YouTube live radio stations
/// and HLS-only VOD tracks without external tools).
struct HlsAudioStream {
    rx: mpsc::Receiver<Result<Vec<u8>, String>>,
    current: Vec<u8>,
    offset: usize,
    pos: u64,
    eof: bool,
    detected_ext: &'static str,
    is_live: bool,
    cancelled: Arc<AtomicBool>,
}

impl Drop for HlsAudioStream {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl HlsAudioStream {
    fn open(url: String, headers: &[(String, String)]) -> Result<Self, AudioError> {
        let client = shared_http_client().clone();
        let header_map = build_header_map(headers);
        let cancelled = Arc::new(AtomicBool::new(false));

        let client_init = client.clone();
        let headers_init = header_map.clone();
        let cancel_bg = Arc::clone(&cancelled);

        let (first_bytes, detected_ext, is_live, rx) = run_io_blocking(async move {
            let mut playlist_url = url;
            let mut playlist_text = fetch_text_async(&client_init, &playlist_url, &headers_init)
                .await
                .map_err(AudioError::Other)?;

            // Follow master playlist to audio-only media playlist when needed.
            if (playlist_text.contains("#EXT-X-STREAM-INF:")
                || playlist_text.contains("#EXT-X-MEDIA:"))
                && let Some(audio_uri) = select_hls_master_audio_uri(&playlist_text, &playlist_url)
            {
                playlist_url = audio_uri;
                playlist_text = fetch_text_async(&client_init, &playlist_url, &headers_init)
                    .await
                    .map_err(AudioError::Other)?;
            }

            let parsed = parse_hls_media_playlist(&playlist_text, &playlist_url);
            if parsed.segments.is_empty() {
                return Err(AudioError::Other(
                    "HLS playlist contained no playable audio segments".into(),
                ));
            }

            // For live streams, start 3 segments back from the live edge (~15s smooth cushion).
            let start_idx = if parsed.is_vod {
                0
            } else {
                parsed.segments.len().saturating_sub(3)
            };

            let mut seen = VecDeque::with_capacity(96);
            for seg in &parsed.segments[..start_idx] {
                remember_seen(&mut seen, seg.clone());
            }

            let first_seg_url = parsed.segments[start_idx].clone();
            remember_seen(&mut seen, first_seg_url.clone());

            let raw_first = fetch_bytes_async(&client_init, &first_seg_url, &headers_init)
                .await
                .map_err(AudioError::Other)?;
            let stripped_first = strip_leading_id3v2(&raw_first).to_vec();
            let detected_ext = if stripped_first.len() >= 2
                && stripped_first[0] == 0xFF
                && (stripped_first[1] & 0xF0) == 0xF0
            {
                "aac"
            } else {
                "mp4"
            };

            let mut last_emitted_seq = parsed
                .media_sequence
                .map(|base| base.saturating_add(start_idx as u64));
            let remaining_initial: Vec<(Option<u64>, String)> = parsed.segments[start_idx + 1..]
                .iter()
                .enumerate()
                .map(|(offset, seg)| {
                    let seq = parsed
                        .media_sequence
                        .map(|base| base.saturating_add((start_idx + 1 + offset) as u64));
                    (seq, seg.clone())
                })
                .collect();
            let is_vod = parsed.is_vod;
            let is_live = !is_vod;
            let poll_delay = Duration::from_secs((parsed.target_duration_secs / 2).clamp(2, 5));

            let (tx, rx) = mpsc::channel(16);
            tokio::spawn(async move {
                // Drain remaining segments from the initial playlist first.
                for (seg_seq, seg_url) in remaining_initial {
                    if cancel_bg.load(Ordering::Acquire) {
                        return;
                    }
                    remember_seen(&mut seen, seg_url.clone());
                    if let Some(seq) = seg_seq {
                        last_emitted_seq = Some(last_emitted_seq.map_or(seq, |prev| prev.max(seq)));
                    }
                    if let Ok(raw) = fetch_bytes_async(&client_init, &seg_url, &headers_init).await
                    {
                        let clean = strip_leading_id3v2(&raw).to_vec();
                        if !clean.is_empty() && tx.send(Ok(clean)).await.is_err() {
                            return;
                        }
                    }
                }

                if is_vod {
                    return;
                }

                // Live playlist refresh loop (RFC 8216 media-sequence + URL deduplication).
                let mut consecutive_failures = 0u32;
                while !cancel_bg.load(Ordering::Acquire) {
                    tokio::time::sleep(poll_delay).await;
                    if cancel_bg.load(Ordering::Acquire) {
                        return;
                    }

                    let Ok(next_text) =
                        fetch_text_async(&client_init, &playlist_url, &headers_init).await
                    else {
                        consecutive_failures += 1;
                        if consecutive_failures >= 5 {
                            let _ = tx.send(Err("live HLS stream disconnected".into())).await;
                            return;
                        }
                        continue;
                    };
                    consecutive_failures = 0;

                    let refreshed = parse_hls_media_playlist(&next_text, &playlist_url);
                    for (idx, seg_url) in refreshed.segments.into_iter().enumerate() {
                        if cancel_bg.load(Ordering::Acquire) {
                            return;
                        }
                        let seg_seq = refreshed
                            .media_sequence
                            .map(|base| base.saturating_add(idx as u64));
                        if let (Some(seq), Some(last)) = (seg_seq, last_emitted_seq)
                            && seq <= last
                        {
                            continue;
                        }
                        if seen.iter().any(|s| s == &seg_url) {
                            continue;
                        }
                        remember_seen(&mut seen, seg_url.clone());
                        if let Some(seq) = seg_seq {
                            last_emitted_seq =
                                Some(last_emitted_seq.map_or(seq, |prev| prev.max(seq)));
                        }
                        if let Ok(raw) =
                            fetch_bytes_async(&client_init, &seg_url, &headers_init).await
                        {
                            let clean = strip_leading_id3v2(&raw).to_vec();
                            if !clean.is_empty() && tx.send(Ok(clean)).await.is_err() {
                                return;
                            }
                        }
                    }
                    if refreshed.is_vod {
                        return;
                    }
                }
            });

            Ok((stripped_first, detected_ext, is_live, rx))
        })?;

        Ok(Self {
            rx,
            current: first_bytes,
            offset: 0,
            pos: 0,
            eof: false,
            detected_ext,
            is_live,
            cancelled,
        })
    }

    fn recv_next(&mut self) -> Option<Result<Vec<u8>, String>> {
        if tokio::runtime::Handle::try_current().is_ok() {
            loop {
                match self.rx.try_recv() {
                    Ok(item) => return Some(item),
                    Err(mpsc::error::TryRecvError::Disconnected) => return None,
                    Err(mpsc::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        } else {
            self.rx.blocking_recv()
        }
    }
}

fn remember_seen(seen: &mut VecDeque<String>, url: String) {
    if seen.len() >= 96 {
        seen.pop_front();
    }
    seen.push_back(url);
}

async fn fetch_text_async(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
) -> Result<String, String> {
    let resp = tokio::time::timeout(
        Duration::from_secs(15),
        client.get(url).headers(headers.clone()).send(),
    )
    .await
    .map_err(|_| "timed out fetching HLS playlist".to_string())?
    .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HLS playlist HTTP {}", resp.status().as_u16()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

async fn fetch_bytes_async(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
) -> Result<Vec<u8>, String> {
    let resp = tokio::time::timeout(
        Duration::from_secs(15),
        client.get(url).headers(headers.clone()).send(),
    )
    .await
    .map_err(|_| "timed out fetching HLS segment".to_string())?
    .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HLS segment HTTP {}", resp.status().as_u16()));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| e.to_string())
}

impl Read for HlsAudioStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.offset >= self.current.len() {
            if self.eof {
                return Ok(0);
            }
            match self.recv_next() {
                Some(Ok(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.current = chunk;
                    self.offset = 0;
                }
                Some(Err(msg)) => {
                    self.eof = true;
                    return Err(io::Error::other(msg));
                }
                None => {
                    self.eof = true;
                    return Ok(0);
                }
            }
        }
        let avail = self.current.len() - self.offset;
        let n = avail.min(buf.len());
        buf[..n].copy_from_slice(&self.current[self.offset..self.offset + n]);
        self.offset += n;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for HlsAudioStream {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        match style {
            SeekFrom::Current(0) => Ok(self.pos),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "live HLS stream is not seekable",
            )),
        }
    }
}

impl MediaSource for HlsAudioStream {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// Probed container reader, instantiated audio decoder, and normalized stream metadata.
pub struct OpenedTrack {
    pub format: Box<dyn FormatReader>,
    pub decoder: Box<dyn AudioDecoder>,
    pub track_id: u32,
    pub sample_rate: u32,
    pub channels: usize,
    pub time_base: Option<TimeBase>,
    pub start_ts: Timestamp,
    pub duration_secs: f64,
    pub is_live: bool,
    pub codec_name: String,
    /// How many frames come before the song that its packets say nothing of, as in Ogg files with Opus.
    pub(crate) lead_frames: usize,
    /// Of a song that is loaded while it plays.
    pub watch: Option<StreamWatch>,
    /// It has jumped, and nothing has been read since.
    pub has_jumped: bool,
}

impl OpenedTrack {
    /// Whether it can go on from there without waiting for more of it to be loaded.
    pub(crate) fn is_loaded_at(&self, secs: f64) -> bool {
        let share = secs / self.duration_secs;
        let watch = self.watch.as_ref();
        watch.is_none_or(|watch| watch.buf().has_share(share))
    }

    /// How many frames of a packet come before the song, and how many after it. The decoder for Opus leaves
    /// that to us, and the others do it themselves.
    pub(crate) fn padding(&self, packet: &Packet) -> (usize, usize) {
        if self.codec_name != "opus" {
            return (0, 0);
        }
        let frames = |ticks: u64| {
            let time = self.time_base?.calc_duration(Ticks::new(ticks))?;
            Some((time.as_secs_f64() * f64::from(self.sample_rate)).round() as usize)
        };
        let before = u64::try_from(packet.pts.get().saturating_neg()).unwrap_or(0);
        (
            frames(before.max(packet.trim_start.get())).unwrap_or(0),
            frames(packet.trim_end.get()).unwrap_or(0),
        )
    }
}

/// Whether it comes in pieces that are fetched one after the other, as live streams do.
pub(crate) fn is_hls(source: &AudioSource) -> bool {
    match source {
        AudioSource::LocalFile { .. } => false,
        AudioSource::RemoteUrl { url, ext_hint, .. } => {
            ext_hint.as_deref() == Some("m3u8") || is_hls_url(url)
        }
    }
}

/// Opens a local file or remote HTTP Range stream, probes its container format, and initializes
/// the matching Symphonia audio decoder (including pure-Rust Opus).
pub fn open_audio_source(source: &AudioSource) -> Result<OpenedTrack, AudioError> {
    let mut hint = Hint::new();
    let mut is_live = false;
    let mut watch = None;

    let mss = match source {
        AudioSource::LocalFile { path, .. } => {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                hint.with_extension(ext);
            }
            let file = File::open(path)?;
            MediaSourceStream::new(Box::new(file), Default::default())
        }
        AudioSource::RemoteUrl {
            url,
            headers,
            content_length,
            ext_hint,
            ..
        } => {
            if is_hls(source) {
                let hls_source = HlsAudioStream::open(url.clone(), headers)?;
                is_live = hls_source.is_live;
                hint.with_extension(hls_source.detected_ext);
                MediaSourceStream::new(Box::new(hls_source), Default::default())
            } else {
                if let Some(ext) = ext_hint.as_deref() {
                    hint.with_extension(ext);
                }
                let http_source =
                    HttpRangeMediaSource::open(url.clone(), headers, *content_length)?;
                watch = http_source.watch();
                MediaSourceStream::new(Box::new(http_source), Default::default())
            }
        }
    };

    let format = symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or(AudioError::NoAudioTrack)?;

    let track_id = track.id;
    let time_base = track.time_base;
    let start_ts = track.start_ts;
    let num_frames = track.num_frames;
    let delay = track.delay.filter(|_| start_ts.get() == 0);
    let track_duration = track.duration;

    let audio_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or(AudioError::NoAudioTrack)?
        .clone();

    let decoder =
        shared_codecs().make_audio_decoder(&audio_params, &AudioDecoderOptions::default())?;

    let sample_rate = decoder
        .codec_params()
        .sample_rate
        .or(audio_params.sample_rate)
        .unwrap_or(48_000);
    let channels = decoder
        .codec_params()
        .channels
        .as_ref()
        .or(audio_params.channels.as_ref())
        .map(|c| c.count())
        .filter(|&c| c > 0)
        .unwrap_or(2);
    let codec_name = decoder.codec_info().short_name.to_string();
    let lead_frames = delay.filter(|_| codec_name == "opus").unwrap_or(0) as usize;

    let media_info = format.media_info();
    let duration_secs = if is_live {
        0.0
    } else {
        track_duration
            .and_then(|dur| time_base.and_then(|tb| tb.calc_duration(dur)))
            .or_else(|| {
                media_info
                    .duration
                    .and_then(|dur| media_info.time_base.and_then(|tb| tb.calc_duration(dur)))
            })
            .map(|t| t.as_secs_f64())
            .or_else(|| num_frames.map(|frames| frames as f64 / sample_rate.max(1) as f64))
            .unwrap_or(0.0)
            .max(0.0)
    };

    // Its first sound can be played at once then
    if let Some(watch) = &watch {
        watch.wait_until_ready();
    }

    Ok(OpenedTrack {
        format,
        decoder,
        track_id,
        sample_rate,
        channels,
        time_base,
        start_ts,
        duration_secs,
        is_live,
        codec_name,
        lead_frames,
        watch,
        has_jumped: false,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use symphonia_core::codecs::audio::well_known::{CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_OPUS};

    #[test]
    fn register_codecs_includes_opus_and_builtin_decoders() {
        let registry = register_codecs();
        assert!(
            registry.get_audio_decoder(CODEC_ID_OPUS).is_some(),
            "symphonia-opus decoder must be registered"
        );
        assert!(registry.get_audio_decoder(CODEC_ID_MP3).is_some());
        assert!(registry.get_audio_decoder(CODEC_ID_FLAC).is_some());
    }

    #[test]
    fn parse_content_range_extracts_total_length() {
        assert_eq!(
            parse_content_range_total("bytes 0-262143/1048576"),
            Some(1_048_576)
        );
        assert_eq!(parse_content_range_total("bytes 0-100/*"), None);
        assert_eq!(parse_content_range_total("invalid"), None);
    }

    pub(crate) fn spawn_mock_http_server(
        payload: Vec<u8>,
        support_range: bool,
        max_requests: usize,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let request_count = Arc::new(AtomicUsize::new(0));
        let count_clone = Arc::clone(&request_count);

        std::thread::spawn(move || {
            for _ in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                count_clone.fetch_add(1, Ordering::SeqCst);
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);

                let range = req_text
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                    .and_then(|l| l.split_once(':'))
                    .map(|(_, v)| v.trim().to_string());

                if support_range
                    && let Some(r) = range
                    && let Some(spec) = r.strip_prefix("bytes=")
                    && let Some((s_str, e_str)) = spec.split_once('-')
                    && let Ok(start) = s_str.parse::<usize>()
                {
                    let total = payload.len();
                    if start >= total {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                    let end = e_str.parse::<usize>().unwrap_or(total - 1).min(total - 1);
                    let body = &payload[start..=end];
                    let _ = write!(
                        stream,
                        "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(body);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(&payload);
                }
                let _ = stream.flush();
            }
        });

        (format!("http://{addr}/audio.bin"), request_count)
    }

    /// Sends `parts` of the song, one for each request, and answers any other with 403. The last one stays open.
    fn spawn_broken_server(song: Vec<u8>, parts: Vec<std::ops::Range<usize>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        std::thread::spawn(move || {
            let mut parts = parts.into_iter().peekable();
            let mut open = Vec::new();
            while let Ok((mut stream, _)) = listener.accept() {
                let mut asked = [0u8; 2048];
                let n = stream.read(&mut asked).unwrap_or(0);
                let asked = String::from_utf8_lossy(&asked[..n]).to_ascii_lowercase();
                let total = song.len();
                let Some(part) = parts
                    .next()
                    .filter(|part| asked.contains(&format!("bytes={}-", part.start)))
                else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
                    );
                    continue;
                };
                let (from, end) = (part.start, total - 1);
                let _ = write!(
                    stream,
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{end}/{total}\r\nContent-Length: {}\r\n\r\n",
                    total - from
                );
                let _ = stream.write_all(&song[part]);
                if parts.peek().is_none() {
                    open.push(stream);
                }
            }
        });
        format!("http://{addr}/song")
    }

    fn song() -> Vec<u8> {
        (0..400_000_u32).map(|n| (n % 251) as u8).collect()
    }

    #[test]
    fn a_broken_connection_goes_on_where_it_was() {
        let song = song();
        let parts = vec![0..150_000, 150_000..300_000, 300_000..400_000];
        let url = spawn_broken_server(song.clone(), parts);
        let mut source = HttpRangeMediaSource::open(url, &[], None).unwrap();
        let mut heard = Vec::new();
        source.read_to_end(&mut heard).unwrap();
        assert!(heard == song);
    }

    #[test]
    fn an_address_that_ran_out_is_an_error() {
        let url = spawn_broken_server(song(), vec![0..150_000, 0..0]);
        let mut source = HttpRangeMediaSource::open(url, &[], None).unwrap();
        let mut heard = Vec::new();
        let error = source.read_to_end(&mut heard).unwrap_err();
        assert!(error.to_string().contains("403"), "{error}");
        assert_eq!(heard.len(), 150_000);
    }

    #[test]
    fn a_wait_for_data_can_be_ended() {
        let song = song();
        let url = spawn_broken_server(song, std::iter::once(0..100_000).collect());
        let mut source = HttpRangeMediaSource::open(url, &[], None).unwrap();
        let watch = source.watch().unwrap();
        let reader = std::thread::spawn(move || source.read_to_end(&mut Vec::new()));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!watch.is_ready() && !reader.is_finished());
        watch.give_up();
        assert!(reader.join().unwrap().is_err());
        assert!(watch.is_ready() && watch.is_given_up());
    }

    #[test]
    fn http_range_source_seeks_and_caches_chunks() {
        let test_chunk_size = 64 * 1024u64;
        let payload: Vec<u8> = (0..(test_chunk_size as usize + 1024))
            .map(|i| (i % 251) as u8)
            .collect();
        let (url, req_count) = spawn_mock_http_server(payload.clone(), true, 4);

        let mut src = HttpRangeMediaSource::open_chunked_with_size(
            shared_http_client().clone(),
            url,
            build_header_map(&[]),
            None,
            test_chunk_size,
        )
        .expect("open chunked range source");
        assert!(src.is_seekable());
        assert_eq!(src.byte_len(), Some(payload.len() as u64));
        assert_eq!(req_count.load(Ordering::SeqCst), 1);

        // Read from chunk 0 (served from pre-fetched cache -> 0 new HTTP requests).
        let mut head = [0u8; 64];
        src.read_exact(&mut head).expect("read head");
        assert_eq!(&head, &payload[..64]);
        assert_eq!(req_count.load(Ordering::SeqCst), 1);

        // Seek into chunk 1 -> triggers 1 range fetch.
        src.seek(SeekFrom::Start(test_chunk_size + 10))
            .expect("seek chunk 1");
        let mut tail = [0u8; 32];
        src.read_exact(&mut tail).expect("read tail");
        assert_eq!(
            &tail,
            &payload[test_chunk_size as usize + 10..test_chunk_size as usize + 42]
        );
        assert_eq!(req_count.load(Ordering::SeqCst), 2);

        // Seek back into chunk 0 -> served directly from LRU cache (still 2 requests total!).
        src.seek(SeekFrom::Start(100))
            .expect("seek back to chunk 0");
        let mut cached = [0u8; 32];
        src.read_exact(&mut cached).expect("read cached");
        assert_eq!(&cached, &payload[100..132]);
        assert_eq!(req_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn http_range_source_falls_back_gracefully_without_range_support() {
        let payload: Vec<u8> = (0..(PROGRESSIVE_PREBUFFER_BYTES + 12_345))
            .map(|i| (i % 199) as u8)
            .collect();
        let (url, req_count) = spawn_mock_http_server(payload.clone(), false, 2);

        let mut src = HttpRangeMediaSource::open(url, &[], None).expect("open progressive source");
        assert!(src.is_seekable());
        assert_eq!(src.byte_len(), Some(payload.len() as u64));

        // Single HTTP request serves the entire track and supports instant seeking!
        let mut read_all = Vec::new();
        src.read_to_end(&mut read_all)
            .expect("read progressive stream");
        assert_eq!(read_all, payload);
        assert_eq!(req_count.load(Ordering::SeqCst), 1);

        src.seek(SeekFrom::Start(1024)).expect("seek inside buffer");
        let mut slice = [0u8; 32];
        src.read_exact(&mut slice).expect("read after seek");
        assert_eq!(&slice, &payload[1024..1056]);
        assert_eq!(req_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn hls_helpers_strip_id3_and_parse_playlists() {
        // ID3v2.3 header with synchsafe size 4 + 4 bytes payload + ADTS sync word 0xFFF1
        let mut seg = vec![b'I', b'D', b'3', 3, 0, 0, 0, 0, 0, 4, 1, 2, 3, 4];
        seg.extend_from_slice(&[0xFF, 0xF1, 0x50, 0x80]);
        assert_eq!(strip_leading_id3v2(&seg), &[0xFF, 0xF1, 0x50, 0x80]);

        let master = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"low\",URI=\"https://cdn.example/itag/233/index.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"high\",DEFAULT=YES,URI=\"https://cdn.example/itag/234/index.m3u8\"\n";
        assert_eq!(
            select_hls_master_audio_uri(master, "https://cdn.example/master.m3u8").as_deref(),
            Some("https://cdn.example/itag/234/index.m3u8")
        );

        let media = "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:1656387\n#EXTINF:5.0,\nseg1.ts\n#EXTINF:5.0,\nseg2.ts\n";
        let parsed = parse_hls_media_playlist(media, "https://cdn.example/live/index.m3u8");
        assert!(!parsed.is_vod);
        assert_eq!(parsed.target_duration_secs, 5);
        assert_eq!(parsed.media_sequence, Some(1_656_387));
        assert_eq!(
            parsed.segments,
            vec![
                "https://cdn.example/live/seg1.ts".to_string(),
                "https://cdn.example/live/seg2.ts".to_string(),
            ]
        );
    }
}

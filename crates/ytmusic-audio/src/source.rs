use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Mutex, OnceLock};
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
use symphonia_core::units::{TimeBase, Timestamp};
use symphonia_opus::OpusDecoder;
use thiserror::Error;
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};
use tokio::sync::mpsc;

use crate::types::AudioSource;

/// Size of each HTTP Range fetch block (256 KiB).
const HTTP_CHUNK_SIZE: u64 = 256 * 1024;

/// Number of 256 KiB blocks retained in the LRU cache (16 × 256 KiB = 4 MiB).
const HTTP_CACHE_CAPACITY: usize = 16;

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
            .timeout(Duration::from_secs(30))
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

struct SequentialStream {
    rx: mpsc::Receiver<Result<Vec<u8>, String>>,
    current: Vec<u8>,
    offset: usize,
    eof: bool,
}

impl SequentialStream {
    fn recv_next(&mut self) -> Option<Result<Vec<u8>, String>> {
        if tokio::runtime::Handle::try_current().is_ok() {
            loop {
                match self.rx.try_recv() {
                    Ok(item) => return Some(item),
                    Err(mpsc::error::TryRecvError::Disconnected) => return None,
                    Err(mpsc::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            }
        } else {
            self.rx.blocking_recv()
        }
    }

    fn read_bytes(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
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
        let n = avail.min(dst.len());
        dst[..n].copy_from_slice(&self.current[self.offset..self.offset + n]);
        self.offset += n;
        Ok(n)
    }
}

/// Seekable HTTP `MediaSource` backed by 256 KiB Range requests with a 4 MiB (16-chunk) LRU cache.
/// Gracefully falls back to sequential streaming when the upstream server does not support Range requests.
pub struct HttpRangeMediaSource {
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    pos: u64,
    total_len: Option<u64>,
    supports_ranges: bool,
    cache: Vec<CachedChunk>,
    lru_clock: u64,
    fallback: Mutex<Option<SequentialStream>>,
}

impl HttpRangeMediaSource {
    /// Opens a remote HTTP/HTTPS audio stream, pre-fetching the first 256 KiB chunk to validate
    /// range support, discover total length, and warm container headers for instant probing.
    pub fn open(
        url: String,
        headers: &[(String, String)],
        content_length: Option<u64>,
    ) -> Result<Self, AudioError> {
        let client = shared_http_client().clone();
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

        let initial_end = match content_length {
            Some(len) if len > 0 => (len - 1).min(HTTP_CHUNK_SIZE - 1),
            _ => HTTP_CHUNK_SIZE - 1,
        };
        let range_header = format!("bytes=0-{initial_end}");

        let client_clone = client.clone();
        let url_clone = url.clone();
        let headers_clone = header_map.clone();

        enum InitResult {
            Partial {
                first_chunk: Vec<u8>,
                total_len: Option<u64>,
            },
            Full {
                total_len: Option<u64>,
                stream: SequentialStream,
            },
        }

        let init = run_io_blocking(async move {
            let mut resp = client_clone
                .get(&url_clone)
                .headers(headers_clone.clone())
                .header(RANGE, range_header.clone())
                .send()
                .await?;

            // Retry once after a short delay if YouTube's `available_at` warmup window
            // had slight clock skew and briefly returned 403 on the initial range request.
            if resp.status() == StatusCode::FORBIDDEN {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                resp = client_clone
                    .get(&url_clone)
                    .headers(headers_clone)
                    .header(RANGE, range_header)
                    .send()
                    .await?;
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
                let total_len = parsed_total.or(if (bytes.len() as u64) < HTTP_CHUNK_SIZE {
                    Some(bytes.len() as u64)
                } else {
                    None
                });
                Ok(InitResult::Partial {
                    first_chunk: bytes,
                    total_len,
                })
            } else if status.is_success() {
                let resp_len = resp
                    .headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .or(content_length);

                let (tx, rx) = mpsc::channel(8);
                let mut byte_stream = resp.bytes_stream();
                tokio::spawn(async move {
                    while let Some(item) = byte_stream.next().await {
                        match item {
                            Ok(b) => {
                                if tx.send(Ok(b.to_vec())).await.is_err() {
                                    break;
                                }
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e.to_string())).await;
                                break;
                            }
                        }
                    }
                });

                Ok(InitResult::Full {
                    total_len: resp_len,
                    stream: SequentialStream {
                        rx,
                        current: Vec::new(),
                        offset: 0,
                        eof: false,
                    },
                })
            } else {
                Err(AudioError::HttpStatus {
                    status: status.as_u16(),
                })
            }
        })?;

        match init {
            InitResult::Partial {
                first_chunk,
                total_len,
            } => {
                let mut cache = Vec::with_capacity(HTTP_CACHE_CAPACITY);
                cache.push(CachedChunk {
                    index: 0,
                    data: first_chunk,
                    last_used: 1,
                });
                Ok(Self {
                    client,
                    url,
                    headers: header_map,
                    pos: 0,
                    total_len,
                    supports_ranges: true,
                    cache,
                    lru_clock: 1,
                    fallback: Mutex::new(None),
                })
            }
            InitResult::Full { total_len, stream } => Ok(Self {
                client,
                url,
                headers: header_map,
                pos: 0,
                total_len,
                supports_ranges: false,
                cache: Vec::new(),
                lru_clock: 0,
                fallback: Mutex::new(Some(stream)),
            }),
        }
    }

    fn fetch_chunk(&mut self, chunk_index: u64) -> io::Result<&[u8]> {
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let clock = self.lru_clock;

        if let Some(pos) = self.cache.iter().position(|c| c.index == chunk_index) {
            self.cache[pos].last_used = clock;
            return Ok(&self.cache[pos].data);
        }

        let start = chunk_index * HTTP_CHUNK_SIZE;
        if let Some(total) = self.total_len
            && start >= total
        {
            return Ok(&[]);
        }

        let mut end = start + HTTP_CHUNK_SIZE - 1;
        if let Some(total) = self.total_len
            && total > 0
        {
            end = end.min(total - 1);
        }

        let range_val = format!("bytes={start}-{end}");
        let mut last_err: Option<io::Error> = None;

        for attempt in 0..2 {
            let client = self.client.clone();
            let url = self.url.clone();
            let headers = self.headers.clone();
            let range_str = range_val.clone();

            let fetched = run_io_blocking(async move {
                let resp = client
                    .get(&url)
                    .headers(headers)
                    .header(RANGE, range_str)
                    .send()
                    .await
                    .map_err(io::Error::other)?;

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
                        let slice_end = (s + HTTP_CHUNK_SIZE as usize).min(raw.len());
                        raw[s..slice_end].to_vec()
                    } else {
                        Vec::new()
                    }
                } else {
                    raw
                };
                Ok((data, total))
            });

            match fetched {
                Ok((data, discovered_total)) => {
                    if let Some(total) = discovered_total {
                        self.total_len = Some(total);
                    } else if (data.len() as u64) < (end - start + 1) && self.total_len.is_none() {
                        self.total_len = Some(start + data.len() as u64);
                    }

                    if self.cache.len() >= HTTP_CACHE_CAPACITY
                        && let Some((evict_idx, _)) = self
                            .cache
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, c)| c.last_used)
                    {
                        self.cache.swap_remove(evict_idx);
                    }

                    self.cache.push(CachedChunk {
                        index: chunk_index,
                        data,
                        last_used: clock,
                    });
                    let last = self.cache.len() - 1;
                    return Ok(&self.cache[last].data);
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

        if !self.supports_ranges {
            let mut guard = self
                .fallback
                .lock()
                .map_err(|_| io::Error::other("fallback stream mutex poisoned"))?;
            let Some(stream) = guard.as_mut() else {
                return Ok(0);
            };
            let n = stream.read_bytes(buf)?;
            self.pos += n as u64;
            return Ok(n);
        }

        if let Some(total) = self.total_len
            && self.pos >= total
        {
            return Ok(0);
        }

        let chunk_index = self.pos / HTTP_CHUNK_SIZE;
        let offset_in_chunk = (self.pos % HTTP_CHUNK_SIZE) as usize;
        let chunk = self.fetch_chunk(chunk_index)?;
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

impl Seek for HttpRangeMediaSource {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        if !self.supports_ranges {
            return match style {
                SeekFrom::Current(0) => Ok(self.pos),
                _ => Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "upstream HTTP stream does not support range seeking",
                )),
            };
        }

        let target: i128 = match style {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
            SeekFrom::End(delta) => {
                let total = self.total_len.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "cannot seek from end without known content length",
                    )
                })?;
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
        self.supports_ranges
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len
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
    pub codec_name: String,
}

/// Opens a local file or remote HTTP Range stream, probes its container format, and initializes
/// the matching Symphonia audio decoder (including pure-Rust Opus).
pub fn open_audio_source(source: &AudioSource) -> Result<OpenedTrack, AudioError> {
    let mut hint = Hint::new();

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
            if let Some(ext) = ext_hint.as_deref() {
                hint.with_extension(ext);
            }
            let http_source = HttpRangeMediaSource::open(url.clone(), headers, *content_length)?;
            MediaSourceStream::new(Box::new(http_source), Default::default())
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

    let media_info = format.media_info();
    let duration_secs = track_duration
        .and_then(|dur| time_base.and_then(|tb| tb.calc_duration(dur)))
        .or_else(|| {
            media_info
                .duration
                .and_then(|dur| media_info.time_base.and_then(|tb| tb.calc_duration(dur)))
        })
        .map(|t| t.as_secs_f64())
        .or_else(|| num_frames.map(|frames| frames as f64 / sample_rate.max(1) as f64))
        .unwrap_or(0.0)
        .max(0.0);

    Ok(OpenedTrack {
        format,
        decoder,
        track_id,
        sample_rate,
        channels,
        time_base,
        start_ts,
        duration_secs,
        codec_name,
    })
}

#[cfg(test)]
mod tests {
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

    fn spawn_mock_http_server(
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

    #[test]
    fn http_range_source_seeks_and_caches_chunks() {
        let payload: Vec<u8> = (0..(HTTP_CHUNK_SIZE as usize + 1024))
            .map(|i| (i % 251) as u8)
            .collect();
        let (url, req_count) = spawn_mock_http_server(payload.clone(), true, 4);

        let mut src = HttpRangeMediaSource::open(url, &[], None).expect("open range source");
        assert!(src.is_seekable());
        assert_eq!(src.byte_len(), Some(payload.len() as u64));
        assert_eq!(req_count.load(Ordering::SeqCst), 1);

        // Read from chunk 0 (served from pre-fetched cache -> 0 new HTTP requests).
        let mut head = [0u8; 64];
        src.read_exact(&mut head).expect("read head");
        assert_eq!(&head, &payload[..64]);
        assert_eq!(req_count.load(Ordering::SeqCst), 1);

        // Seek into chunk 1 -> triggers 1 range fetch.
        src.seek(SeekFrom::Start(HTTP_CHUNK_SIZE + 10))
            .expect("seek chunk 1");
        let mut tail = [0u8; 32];
        src.read_exact(&mut tail).expect("read tail");
        assert_eq!(
            &tail,
            &payload[HTTP_CHUNK_SIZE as usize + 10..HTTP_CHUNK_SIZE as usize + 42]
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
        let payload: Vec<u8> = (0..4096).map(|i| (i % 199) as u8).collect();
        let (url, _) = spawn_mock_http_server(payload.clone(), false, 2);

        let mut src = HttpRangeMediaSource::open(url, &[], None).expect("open fallback source");
        assert!(!src.is_seekable());
        assert_eq!(src.byte_len(), Some(payload.len() as u64));

        let mut read_all = Vec::new();
        src.read_to_end(&mut read_all)
            .expect("read fallback stream");
        assert_eq!(read_all, payload);
    }
}

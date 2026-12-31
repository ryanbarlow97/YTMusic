use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::source::io_runtime;
use crate::types::{AudioEvent, VideoFrame};

const VIDEO_FPS: f64 = 24.0;
const VIDEO_MAX_WIDTH: u32 = 1920;

/// Shared lock-free playback clock updated by `AudioEngine` and observed by `VideoDecoder`.
pub(crate) struct PlaybackClock {
    position_bits: AtomicU64,
    playing: AtomicBool,
    speed_bits: AtomicU32,
}

impl PlaybackClock {
    pub(crate) fn new() -> Self {
        Self {
            position_bits: AtomicU64::new(0.0_f64.to_bits()),
            playing: AtomicBool::new(false),
            speed_bits: AtomicU32::new(1.0_f32.to_bits()),
        }
    }

    #[inline]
    pub(crate) fn set_position(&self, secs: f64) {
        self.position_bits
            .store(secs.max(0.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn position(&self) -> f64 {
        f64::from_bits(self.position_bits.load(Ordering::Relaxed))
    }

    #[inline]
    pub(crate) fn set_playing(&self, playing: bool) {
        self.playing.store(playing, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    #[inline]
    pub(crate) fn set_speed(&self, speed: f32) {
        self.speed_bits
            .store(speed.clamp(0.25, 4.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn speed(&self) -> f32 {
        f32::from_bits(self.speed_bits.load(Ordering::Relaxed))
    }
}

/// Optional runtime `ffmpeg` video decoder that streams RGBA frames synchronized to the audio clock.
/// Safely stays idle if `ffmpeg` is unavailable on the host system, and kills the child on drop.
pub struct VideoDecoder {
    cancel: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
}

impl VideoDecoder {
    /// Starts streaming RGBA frames from `url` beginning at `start_secs`, emitting
    /// `AudioEvent::VideoFrame` paced to `clock`.
    pub(crate) fn spawn(
        url: String,
        headers: Vec<(String, String)>,
        start_secs: f64,
        clock: Arc<PlaybackClock>,
        events: broadcast::Sender<AudioEvent>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_flag = Arc::clone(&cancel);

        let task = io_runtime().spawn(async move {
            run_video_pipeline(
                url,
                headers,
                start_secs.max(0.0),
                clock,
                events,
                cancel_flag,
            )
            .await;
        });

        Self {
            cancel,
            task: Some(task),
        }
    }

    /// Stops video decoding immediately and kills any active `ffmpeg` subprocess.
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = self.task.take() {
            handle.abort();
        }
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn format_ffmpeg_headers(headers: &[(String, String)]) -> Option<String> {
    let mut formatted = String::new();
    for (k, v) in headers {
        let k = k.trim();
        let v = v.trim();
        if k.is_empty()
            || k.contains('\r')
            || k.contains('\n')
            || v.contains('\r')
            || v.contains('\n')
        {
            continue;
        }
        formatted.push_str(k);
        formatted.push_str(": ");
        formatted.push_str(v);
        formatted.push_str("\r\n");
    }
    if formatted.is_empty() {
        None
    } else {
        Some(formatted)
    }
}

fn compute_scaled_dimensions(src_w: u32, src_h: u32) -> Option<(u32, u32)> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    if src_w <= VIDEO_MAX_WIDTH {
        let out_h = ((src_h as f64 / 2.0).round() as u32 * 2).max(2);
        Some((src_w, out_h))
    } else {
        let scaled_h = (src_h as f64) * (VIDEO_MAX_WIDTH as f64) / (src_w as f64);
        let out_h = ((scaled_h / 2.0).round() as u32 * 2).max(2);
        Some((VIDEO_MAX_WIDTH, out_h))
    }
}

async fn probe_dimensions_ffprobe(url: &str, headers: Option<&str>) -> Option<(u32, u32)> {
    let mut cmd = Command::new("ffprobe");
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
        ]);
    if let Some(h) = headers {
        cmd.arg("-headers").arg(h);
    }
    cmd.arg("-i").arg(url);

    let output = tokio::time::timeout(Duration::from_secs(8), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().find(|l| l.contains('x'))?.trim();
    let (w_str, h_str) = line.split_once('x')?;
    let src_w = w_str.trim().parse::<u32>().ok()?;
    let src_h = h_str.trim().parse::<u32>().ok()?;
    compute_scaled_dimensions(src_w, src_h)
}

/// Parses the output stream's `WxH` dimensions from `ffmpeg` stderr lines (after `Output #0`).
fn parse_ffmpeg_output_dimensions(line: &str) -> Option<(u32, u32)> {
    if !line.contains("Video:") {
        return None;
    }
    for token in line.split(|c: char| c.is_whitespace() || c == ',') {
        let token = token.trim();
        if let Some((w_str, h_str)) = token.split_once('x')
            && !w_str.is_empty()
            && !h_str.is_empty()
            && w_str.chars().all(|c| c.is_ascii_digit())
            && h_str.chars().all(|c| c.is_ascii_digit())
            && let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>())
            && (16..=8192).contains(&w)
            && (16..=8192).contains(&h)
        {
            return Some((w, h));
        }
    }
    None
}

async fn run_video_pipeline(
    url: String,
    headers: Vec<(String, String)>,
    start_secs: f64,
    clock: Arc<PlaybackClock>,
    events: broadcast::Sender<AudioEvent>,
    cancel: Arc<AtomicBool>,
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }

    let header_str = format_ffmpeg_headers(&headers);
    let is_http = url.starts_with("http://") || url.starts_with("https://");

    let mut cmd = Command::new("ffmpeg");
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(["-nostdin", "-hide_banner", "-loglevel", "info"]);

    if is_http {
        cmd.args([
            "-reconnect",
            "1",
            "-reconnect_streamed",
            "1",
            "-reconnect_delay_max",
            "3",
        ]);
    }
    if start_secs > 0.05 {
        cmd.arg("-ss").arg(format!("{start_secs:.3}"));
    }
    if let Some(ref h) = header_str {
        cmd.arg("-headers").arg(h);
    }
    let scale = format!("scale='min({VIDEO_MAX_WIDTH},iw)':-2");
    cmd.arg("-i").arg(&url).args([
        "-an",
        "-vf",
        scale.as_str(),
        "-r",
        "24",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-",
    ]);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!("ffmpeg binary not found; optional video playback staying idle");
            return;
        }
        Err(err) => {
            tracing::debug!("failed to start optional ffmpeg video decoder: {err}");
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        return;
    };
    let Some(stderr) = child.stderr.take() else {
        return;
    };

    // Parse exact output dimensions from ffmpeg's `Output #0` log while draining stderr so
    // the stderr pipe never blocks the child process.
    let (dim_tx, dim_rx) = tokio::sync::oneshot::channel::<(u32, u32)>();
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        let mut in_output_section = false;
        let mut sender = Some(dim_tx);
        while let Ok(Some(line)) = reader.next_line().await {
            if line.starts_with("Output #0") {
                in_output_section = true;
            } else if in_output_section
                && let Some(dims) = parse_ffmpeg_output_dimensions(&line)
                && let Some(tx) = sender.take()
            {
                let _ = tx.send(dims);
            }
        }
    });

    let dims = match tokio::time::timeout(Duration::from_secs(6), dim_rx).await {
        Ok(Ok(d)) => d,
        _ => match probe_dimensions_ffprobe(&url, header_str.as_deref()).await {
            Some(d) => d,
            None => {
                let _ = child.kill().await;
                return;
            }
        },
    };

    let (width, height) = dims;
    let Some(frame_bytes) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        let _ = child.kill().await;
        return;
    };
    if frame_bytes == 0 {
        let _ = child.kill().await;
        return;
    }

    let frame_step = 1.0 / VIDEO_FPS;
    let mut frame_index: u64 = 0;

    while !cancel.load(Ordering::Relaxed) {
        let mut buf = vec![0u8; frame_bytes];
        if stdout.read_exact(&mut buf).await.is_err() {
            break;
        }

        let pts_secs = start_secs + frame_index as f64 * frame_step;
        frame_index += 1;

        // Always emit the initial frame immediately (even when paused), then pace subsequent frames.
        if frame_index > 1 {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill().await;
                    return;
                }
                if !clock.is_playing() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                }
                let audio_pos = clock.position();
                let lead = pts_secs - audio_pos;
                if lead > 0.015 {
                    let speed = clock.speed().max(0.25) as f64;
                    let wait_secs = (lead / speed).min(0.025);
                    tokio::time::sleep(Duration::from_secs_f64(wait_secs)).await;
                } else {
                    break;
                }
            }

            // Drop significantly late frames so video stays tightly synced to audio.
            let audio_pos = clock.position();
            if pts_secs < audio_pos - 0.12 {
                continue;
            }
        }

        let _ = events.send(AudioEvent::VideoFrame(VideoFrame {
            width,
            height,
            pts_secs,
            rgba: Arc::new(buf),
        }));
    }

    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_scaled_dimensions_preserves_even_height_and_caps_width() {
        assert_eq!(compute_scaled_dimensions(3840, 2160), Some((1920, 1080)));
        assert_eq!(compute_scaled_dimensions(1280, 720), Some((1280, 720)));
        assert_eq!(compute_scaled_dimensions(640, 361), Some((640, 362)));
        assert_eq!(compute_scaled_dimensions(0, 1080), None);
    }

    #[test]
    fn parse_ffmpeg_output_dimensions_extracts_resolution() {
        let line = "  Stream #0:0: Video: rawvideo (RGBA / 0x41424752), rgba, 960x540 [SAR 1:1 DAR 16:9], q=2-31, 24 fps";
        assert_eq!(parse_ffmpeg_output_dimensions(line), Some((960, 540)));
    }
}

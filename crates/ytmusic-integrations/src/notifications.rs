//! Cross-platform desktop notifications backed by `notify-rust` 4.19.
//!
//! Dispatches track-change notifications asynchronously on a background worker so the UI thread
//! and async executor are never blocked by D-Bus, WinRT, or macOS notification center calls.

use std::path::{Path, PathBuf};

#[cfg(all(unix, not(target_os = "macos")))]
use notify_rust::Hint;
use notify_rust::{Notification, Timeout};
use ytmusic_core::Track;

const APP_NAME: &str = "YTMusic";
const NOTIFICATION_TIMEOUT_MS: u32 = 4_000;

/// Tracks previously notified tracks so pause/resume and metadata refreshes do not spam
/// duplicate desktop notifications.
#[derive(Debug, Default, Clone)]
pub struct Notifier {
    last_video_id: Option<String>,
}

impl Notifier {
    /// Creates a new track-change notifier with no previously notified track.
    pub fn new() -> Self {
        Self::default()
    }

    /// Emits a non-blocking desktop notification if `track` differs from the last notified track.
    pub fn notify_track_change(&mut self, track: &Track) {
        if self.should_notify_and_record(&track.id) {
            notify_track_change(track);
        }
    }

    /// Returns the video/track ID of the most recently notified track, if any.
    pub fn last_video_id(&self) -> Option<&str> {
        self.last_video_id.as_deref()
    }

    /// Clears deduplication history so the next track change always triggers a notification.
    pub fn reset(&mut self) {
        self.last_video_id = None;
    }

    fn should_notify_and_record(&mut self, video_id: &str) -> bool {
        let id = video_id.trim();
        if id.is_empty() {
            return false;
        }
        if self.last_video_id.as_deref() == Some(id) {
            return false;
        }
        self.last_video_id = Some(id.to_string());
        true
    }
}

/// Spawns a non-blocking background task/thread to display a native desktop notification for
/// `track`, attaching `track.local_cover_path` when it resolves to an existing local image file.
pub fn notify_track_change(track: &Track) {
    let payload = NotificationPayload::from_track(track);
    spawn_notification_worker(move || {
        if let Err(err) = show_payload(&payload) {
            tracing::debug!(%err, title = %payload.title, "Desktop notification skipped");
        }
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NotificationPayload {
    title: String,
    artist: String,
    album: Option<String>,
    cover_path: Option<String>,
}

impl NotificationPayload {
    fn from_track(track: &Track) -> Self {
        let title = {
            let trimmed = track.title.trim();
            if trimmed.is_empty() {
                "Now Playing".to_string()
            } else {
                trimmed.to_string()
            }
        };

        let artist = format_artists(track);
        let album = track
            .album
            .as_ref()
            .map(|album| album.text.trim())
            .filter(|text| !text.is_empty())
            .map(ToString::to_string);
        let cover_path = track
            .local_cover_path
            .as_deref()
            .and_then(resolve_local_cover_path);

        Self {
            title,
            artist,
            album,
            cover_path,
        }
    }

    fn combined_body(&self) -> String {
        match (self.artist.is_empty(), self.album.as_deref()) {
            (false, Some(album)) if !album.eq_ignore_ascii_case(&self.artist) => {
                format!("{} — {}", self.artist, album)
            }
            (false, _) => self.artist.clone(),
            (true, Some(album)) => album.to_string(),
            (true, None) => APP_NAME.to_string(),
        }
    }
}

fn format_artists(track: &Track) -> String {
    let joined: Vec<&str> = track
        .artists
        .iter()
        .map(|artist| artist.text.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if !joined.is_empty() {
        joined.join(", ")
    } else {
        track.author.trim().to_string()
    }
}

fn resolve_local_cover_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let path_str = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    let path = Path::new(path_str);
    if !path.is_file() {
        return None;
    }

    let resolved: PathBuf = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Some(resolved.to_string_lossy().into_owned())
}

fn spawn_notification_worker<F>(job: F)
where
    F: FnOnce() + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(job);
        return;
    }

    if let Err(err) = std::thread::Builder::new()
        .name("ytmusic-notify".to_string())
        .spawn(job)
    {
        tracing::debug!(%err, "Failed to spawn notification worker thread");
    }
}

fn show_payload(payload: &NotificationPayload) -> Result<(), String> {
    let mut notification = Notification::new();
    notification
        .appname(APP_NAME)
        .summary(&payload.title)
        .timeout(Timeout::Milliseconds(NOTIFICATION_TIMEOUT_MS));

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        if !payload.artist.is_empty() {
            notification.subtitle(&payload.artist);
            if let Some(album) = payload
                .album
                .as_deref()
                .filter(|a| !a.eq_ignore_ascii_case(&payload.artist))
            {
                notification.body(album);
            }
        } else {
            notification.body(&payload.combined_body());
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        notification
            .body(&payload.combined_body())
            .icon("audio-x-generic")
            .hint(Hint::Transient(true))
            .hint(Hint::SuppressSound(true));
    }

    if let Some(cover_path) = payload.cover_path.as_deref() {
        notification.image_path(cover_path);
    }

    notification
        .show()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{LikeStatus, Link, VideoType};

    fn sample_track(id: &str, title: &str, artists: &[&str], album: Option<&str>) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            author: artists.first().copied().unwrap_or_default().to_string(),
            artists: artists
                .iter()
                .map(|name| Link {
                    text: (*name).to_string(),
                    browse: None,
                })
                .collect(),
            album: album.map(|name| Link {
                text: name.to_string(),
                browse: None,
            }),
            channel_id: None,
            duration_seconds: 210,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    #[test]
    fn notifier_deduplicates_consecutive_track_ids_and_resets() {
        let mut notifier = Notifier::new();
        assert_eq!(notifier.last_video_id(), None);

        assert!(!notifier.should_notify_and_record(""));
        assert!(!notifier.should_notify_and_record("   "));
        assert_eq!(notifier.last_video_id(), None);

        assert!(notifier.should_notify_and_record("vid_a"));
        assert_eq!(notifier.last_video_id(), Some("vid_a"));
        assert!(!notifier.should_notify_and_record("vid_a"));
        assert!(!notifier.should_notify_and_record(" vid_a "));

        assert!(notifier.should_notify_and_record("vid_b"));
        assert_eq!(notifier.last_video_id(), Some("vid_b"));

        notifier.reset();
        assert_eq!(notifier.last_video_id(), None);
        assert!(notifier.should_notify_and_record("vid_b"));
    }

    #[test]
    fn payload_formats_artists_album_and_cover_path() {
        let mut track = sample_track(
            "abc123",
            "Nightcall",
            &["Kavinsky", "Lovefoxxx"],
            Some("OutRun"),
        );
        track.local_cover_path = Some("/nonexistent/ytmusic-missing-cover.jpg".to_string());

        let payload = NotificationPayload::from_track(&track);
        assert_eq!(payload.title, "Nightcall");
        assert_eq!(payload.artist, "Kavinsky, Lovefoxxx");
        assert_eq!(payload.album.as_deref(), Some("OutRun"));
        assert_eq!(payload.combined_body(), "Kavinsky, Lovefoxxx — OutRun");
        assert_eq!(payload.cover_path, None);

        // Verify resolving an existing file works with and without file:// prefix.
        let temp_path = std::env::temp_dir().join(format!(
            "ytmusic-notify-cover-test-{}.png",
            std::process::id()
        ));
        std::fs::write(&temp_path, b"png").expect("write temp test file");
        let resolved_direct = resolve_local_cover_path(temp_path.to_str().unwrap());
        let resolved_uri =
            resolve_local_cover_path(&format!("file://{}", temp_path.to_str().unwrap()));
        let _ = std::fs::remove_file(&temp_path);

        assert!(resolved_direct.is_some());
        assert_eq!(resolved_direct, resolved_uri);
    }
}

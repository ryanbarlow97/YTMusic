//! Tells which song plays once another one starts: its name, who it is by and its sleeve, as in Electron.

use std::time::Duration;

#[cfg(all(unix, not(target_os = "macos")))]
use notify_rust::{Hint, Image, Urgency};
use notify_rust::{Notification, Timeout};
use tokio::task::JoinHandle;
use ytmusic_core::{Thumbnail, Track};

const APP_NAME: &str = "YTMusic";
const STAYS: Timeout = Timeout::Milliseconds(5_000);
/// It comes without its sleeve if that takes longer.
const PATIENCE: Duration = Duration::from_secs(4);
/// The smallest picture that is larger than this is large enough.
const SLEEVE: u32 = 100;

#[derive(Debug, Default)]
pub struct Notifier {
    last: Option<String>,
    http: reqwest::Client,
    on_its_way: Option<JoinHandle<()>>,
}

impl Notifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// Says it once for every song, and not while the last one goes on after a pause.
    pub fn song_plays(&mut self, track: &Track) {
        if !self.is_new(&track.id) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (title, by) = words(track);
        let sleeve = Sleeve::of(track);
        let http = self.http.clone();
        let tell = runtime.spawn(async move {
            let sleeve = match sleeve {
                Some(sleeve) => tokio::time::timeout(PATIENCE, sleeve.read(http)).await,
                None => Ok(None),
            };
            let sleeve = sleeve.ok().flatten();
            let show = move || {
                if let Err(error) = show(&title, &by, sleeve) {
                    tracing::debug!("No notification: {error}");
                }
            };
            // It waits on D-Bus by itself, which it cannot do on a thread of this runtime
            let thread = std::thread::Builder::new().name("ytmusic-notify".to_owned());
            if let Err(error) = thread.spawn(show) {
                tracing::warn!("No thread for the notification: {error}");
            }
        });
        if let Some(last) = self.on_its_way.replace(tell) {
            last.abort();
        }
    }

    fn is_new(&mut self, id: &str) -> bool {
        let id = id.trim();
        if id.is_empty() || self.last.as_deref() == Some(id) {
            return false;
        }
        self.last = Some(id.to_owned());
        true
    }
}

/// The song and who it is by.
pub(crate) fn words(track: &Track) -> (String, String) {
    let by = track.artists.iter().map(|artist| artist.text.trim());
    let by: Vec<&str> = by.filter(|name| !name.is_empty()).collect();
    let by = if by.is_empty() {
        track.author.trim().to_owned()
    } else {
        by.join(", ")
    };
    (track.title.trim().to_owned(), by)
}

/// Where the picture of a song is.
#[derive(Debug, PartialEq)]
enum Sleeve {
    File(String),
    Web(String),
}

impl Sleeve {
    fn of(track: &Track) -> Option<Self> {
        let is_there = |path: &&str| std::path::Path::new(path).is_file();
        let file = track.local_cover_path.as_deref().filter(is_there);
        file.map(|path| Self::File(path.to_owned()))
            .or_else(|| smallest(&track.thumbnails).map(|url| Self::Web(url.to_owned())))
    }

    async fn read(self, http: reqwest::Client) -> Option<image::RgbImage> {
        let bytes = match self {
            Self::File(path) => tokio::fs::read(path).await.ok()?,
            Self::Web(url) => {
                let answer = http.get(url).send().await.ok()?;
                answer.error_for_status().ok()?.bytes().await.ok()?.to_vec()
            }
        };
        Some(image::load_from_memory(&bytes).ok()?.to_rgb8())
    }
}

fn smallest(pictures: &[Thumbnail]) -> Option<&str> {
    let is_enough =
        |picture: &&Thumbnail| picture.width.min(picture.height) > SLEEVE && picture.url.len() > 8;
    let enough = pictures.iter().filter(is_enough);
    enough
        .min_by_key(|picture| picture.height)
        .map(|picture| picture.url.as_str())
}

fn show(title: &str, by: &str, sleeve: Option<image::RgbImage>) -> Result<(), String> {
    let mut note = Notification::new();
    note.appname(APP_NAME)
        .summary(title)
        .body(by)
        .timeout(STAYS);

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        note.urgency(Urgency::Low)
            .icon("ytmusic")
            .hint(Hint::DesktopEntry("ytmusic".to_owned()))
            .hint(Hint::Transient(true))
            .hint(Hint::SuppressSound(true));
        let sleeve = sleeve.and_then(|sleeve| {
            let (width, height) = (sleeve.width() as i32, sleeve.height() as i32);
            Image::from_rgb(width, height, sleeve.into_raw()).ok()
        });
        if let Some(sleeve) = sleeve {
            // The library asks for it once, and panics if that is while it sends a picture
            let _ = *notify_rust::SPEC_VERSION;
            note.image_data(sleeve);
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    drop(sleeve);

    note.show().map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{LikeStatus, Link, VideoType};

    fn song(id: &str, artists: &[&str]) -> Track {
        let picture = |size: u32| Thumbnail {
            url: format!("https://example.invalid/{size}.jpg"),
            width: size,
            height: size,
        };
        let artist = |name: &&str| Link {
            text: (*name).to_owned(),
            browse: None,
        };
        Track {
            id: id.to_owned(),
            title: " Nightcall ".to_owned(),
            author: "Kavinsky".to_owned(),
            artists: artists.iter().map(artist).collect(),
            album: None,
            channel_id: None,
            duration_seconds: 210,
            thumbnails: vec![picture(60), picture(544), picture(120), picture(226)],
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    #[test]
    fn every_song_is_told_of_once() {
        let mut notifier = Notifier::new();
        assert!(!notifier.is_new("  "));
        assert!(notifier.is_new("a"));
        assert!(!notifier.is_new(" a "));
        assert!(notifier.is_new("b"));
        assert!(notifier.is_new("a"));
    }

    #[test]
    fn it_says_the_song_and_who_it_is_by() {
        let (title, by) = words(&song("a", &["Kavinsky", " ", "Lovefoxxx"]));
        assert_eq!((&*title, &*by), ("Nightcall", "Kavinsky, Lovefoxxx"));
        assert_eq!(words(&song("a", &[])).1, "Kavinsky");
    }

    #[test]
    fn the_smallest_picture_that_is_large_enough_is_taken() {
        let mut track = song("a", &[]);
        let web = Sleeve::Web("https://example.invalid/120.jpg".to_owned());
        assert_eq!(Sleeve::of(&track), Some(web));
        track.local_cover_path = Some("/nowhere/cover.jpg".to_owned());
        assert!(matches!(Sleeve::of(&track), Some(Sleeve::Web(_))));
        track.thumbnails.truncate(1);
        assert_eq!(Sleeve::of(&track), None);
    }
}

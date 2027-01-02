//! Which parts of a video are not music, from the marks of the SponsorBlock community
//! (<https://sponsor.ajay.app>, CC BY-NC-SA 4.0).

use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

const API_URL: &str = "https://sponsor.ajay.app/api/skipSegments";
const TIMEOUT: Duration = Duration::from_secs(4);
/// The fewest that the documentation of SponsorBlock asks for.
const HASH_CHARS: usize = 5;

/// The length of a video is rounded, and differs a little between its sound and its picture.
const SAME_LENGTH_SECS: f64 = 2.0;
/// Jumping over less than this is worse than hearing it.
const SHORTEST_PART_SECS: f64 = 1.0;
/// A wrong mark over a whole video would otherwise race through the queue.
const LEAST_MUSIC_SECS: f64 = 30.0;
/// So close to its end, a part is as good as over.
const NEARLY_OVER_SECS: f64 = 0.5;

/// A part of a video that somebody marked as not being music.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub start_secs: f64,
    pub end_secs: f64,
    /// How long the video was when it was marked. 0 where that is not known.
    pub video_secs: f64,
}

#[derive(Debug, Deserialize)]
struct MarkedVideo {
    #[serde(rename = "videoID")]
    video_id: String,
    segments: Vec<MarkedSegment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkedSegment {
    segment: [f64; 2],
    #[serde(default)]
    action_type: Option<String>,
    #[serde(default)]
    video_duration: f64,
}

/// Asks for the `music_offtopic` parts of a video. SponsorBlock is only told the first
/// characters of a hash, and answers with every video that it could be.
///
/// They are in order. There are none if nobody marked anything. An error does not say that, so
/// it must not be kept as the answer.
pub async fn fetch_marks(client: &reqwest::Client, video_id: &str) -> Result<Vec<Mark>, String> {
    fetch_from(client, API_URL, video_id).await
}

async fn fetch_from(
    client: &reqwest::Client,
    endpoint: &str,
    video_id: &str,
) -> Result<Vec<Mark>, String> {
    let hash = hex::encode(Sha256::digest(video_id));
    let url = format!("{endpoint}/{}?category=music_offtopic", &hash[..HASH_CHARS]);
    let answer = async {
        let response = client.get(url).timeout(TIMEOUT).send().await?;
        let status = response.status().as_u16();
        let body = if status == 200 {
            response.text().await?
        } else {
            String::new()
        };
        Ok::<_, reqwest::Error>((status, body))
    };
    let (status, body) = answer
        .await
        .map_err(|error| format!("request failed: {error}"))?;
    parse_answer(status, &body, video_id)
}

fn parse_answer(status: u16, body: &str, video_id: &str) -> Result<Vec<Mark>, String> {
    let videos: Vec<MarkedVideo> = match status {
        404 => return Ok(Vec::new()),
        200 => serde_json::from_str(body)
            .map_err(|error| format!("invalid SponsorBlock JSON: {error}"))?,
        other => return Err(format!("SponsorBlock HTTP {other}")),
    };
    let mut marks: Vec<Mark> = videos
        .into_iter()
        .filter(|video| video.video_id == video_id)
        .flat_map(|video| video.segments)
        .filter(|found| {
            found
                .action_type
                .as_deref()
                .is_none_or(|kind| kind.eq_ignore_ascii_case("skip"))
        })
        .map(|found| Mark {
            start_secs: found.segment[0],
            end_secs: found.segment[1],
            video_secs: found.video_duration,
        })
        .filter(|mark| mark.start_secs >= 0.0 && mark.end_secs > mark.start_secs)
        .collect();
    marks.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    Ok(marks)
}

/// What to do at a part that is not music.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Skip {
    To(f64),
    /// Nothing but such a part is left.
    SongOver,
}

/// Which parts of a song are left out. Wherever the listener goes, the part around it plays.
#[derive(Debug, Default)]
pub struct Skips {
    marks: Vec<Mark>,
    length: f64,
    parts: Vec<(f64, f64)>,
    /// Where the listener went last, or a part that has been skipped.
    chosen: Option<f64>,
}

impl Skips {
    pub fn set_marks(&mut self, marks: Vec<Mark>, length: f64) {
        self.marks = marks;
        self.length = length;
        self.parts = parts_of(&self.marks, length);
    }

    /// Takes the length of the video, and says whether that is news.
    pub fn fit(&mut self, length: f64) -> bool {
        let is_new = length != self.length;
        if is_new {
            self.length = length;
            self.parts = parts_of(&self.marks, length);
        }
        is_new
    }

    /// From where to where nothing plays, in order.
    pub fn parts(&self) -> &[(f64, f64)] {
        &self.parts
    }

    /// The listener wants to hear what is at `position`.
    pub fn choose(&mut self, position: f64) {
        self.chosen = Some(position);
    }

    /// Where a song starts that is about to play from `position`.
    pub fn start_at(&mut self, position: f64) -> f64 {
        match self.skip_at(position) {
            Some(Skip::To(music)) => music,
            _ => position,
        }
    }

    /// Whether to go on elsewhere than at `position`. Every part is only skipped once, so that
    /// one that cannot be left plays instead.
    pub fn skip_at(&mut self, position: f64) -> Option<Skip> {
        let &(start, end) = self
            .parts
            .iter()
            .find(|(start, end)| *start <= position && position <= end - NEARLY_OVER_SECS)?;
        if self.chosen.is_some_and(|at| start <= at && at < end) {
            return None;
        }
        self.chosen = Some(start);
        Some(if end >= self.length {
            Skip::SongOver
        } else {
            Skip::To(end)
        })
    }

    pub fn next_part_after(&self, position: f64) -> Option<f64> {
        let mut starts = self.parts.iter().map(|(start, _)| *start);
        starts.find(|start| *start > position)
    }

    /// Where the first music is.
    pub fn music_start(&self) -> f64 {
        match self.parts.first() {
            Some(&(start, end)) if start <= 0.0 => end,
            _ => 0.0,
        }
    }

    /// How long the song has played at `position`: since its first music, or since the start of
    /// the video for somebody who is still before that.
    pub fn played_at(&self, position: f64) -> f64 {
        let played = position - self.music_start();
        if played < -NEARLY_OVER_SECS {
            position
        } else {
            played
        }
    }
}

/// The parts that the marks leave out of a video of this length.
fn parts_of(marks: &[Mark], length: f64) -> Vec<(f64, f64)> {
    let mut parts: Vec<(f64, f64)> = Vec::new();
    for mark in marks {
        // The video may have been cut anew since
        let fits = if mark.video_secs > 0.0 {
            (mark.video_secs - length).abs() <= SAME_LENGTH_SECS
        } else {
            mark.end_secs <= length + SAME_LENGTH_SECS
        };
        if !fits || mark.end_secs - mark.start_secs < SHORTEST_PART_SECS {
            continue;
        }
        let start = if mark.start_secs < SHORTEST_PART_SECS {
            0.0
        } else {
            mark.start_secs
        };
        let end = if mark.end_secs > length - SAME_LENGTH_SECS {
            length
        } else {
            mark.end_secs
        };
        match parts.last_mut() {
            Some(last) if start < last.1 + SHORTEST_PART_SECS => last.1 = last.1.max(end),
            _ => parts.push((start, end)),
        }
    }
    parts.retain(|(start, end)| end - start >= SHORTEST_PART_SECS);
    let left_out: f64 = parts.iter().map(|(start, end)| end - start).sum();
    if length - left_out < LEAST_MUSIC_SECS {
        parts.clear();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &str = "e-ORhEE9VVg";

    fn mark(start_secs: f64, end_secs: f64, video_secs: f64) -> Mark {
        Mark {
            start_secs,
            end_secs,
            video_secs,
        }
    }

    /// An intro, a skit and the credits of a video of 200 seconds.
    fn skips() -> Skips {
        let marks = [(0.0, 20.0), (90.0, 110.0), (180.0, 200.0)];
        let mut skips = Skips::default();
        let marks = marks.map(|(start, end)| mark(start, end, 200.0));
        skips.set_marks(marks.to_vec(), 200.0);
        skips
    }

    #[test]
    fn only_the_marks_of_the_video_itself_count() {
        let body = r#"[
            {"videoID": "another0001", "segments": [{"segment": [0.0, 60.0], "actionType": "skip"}]},
            {"videoID": "e-ORhEE9VVg", "segments": [
                {"segment": [90.0, 110.5], "actionType": "skip", "videoDuration": 272.441},
                {"segment": [45.0, 50.0], "actionType": "mute"},
                {"segment": [0.0, 18.25], "actionType": "skip"}
            ]}
        ]"#;
        assert_eq!(
            parse_answer(200, body, VIDEO),
            Ok(vec![mark(0.0, 18.25, 0.0), mark(90.0, 110.5, 272.441)])
        );
        assert_eq!(parse_answer(200, body, "E-ORhEE9VVg"), Ok(Vec::new()));
    }

    #[test]
    fn only_a_real_answer_says_that_there_are_no_marks() {
        for (status, body) in [(404, ""), (200, "[]")] {
            assert_eq!(parse_answer(status, body, VIDEO), Ok(Vec::new()));
        }
        for (status, body) in [(400, ""), (429, ""), (503, ""), (200, "<html>error</html>")] {
            assert!(parse_answer(status, body, VIDEO).is_err());
        }
    }

    #[test]
    fn marks_that_cannot_be_right_are_ignored() {
        let parts = |marks: &[(f64, f64, f64)], length| {
            let marks: Vec<Mark> = marks.iter().map(|m| mark(m.0, m.1, m.2)).collect();
            parts_of(&marks, length)
        };
        // Made for a cut of another length
        assert_eq!(parts(&[(0.0, 20.0, 200.0)], 230.0), []);
        assert_eq!(parts(&[(0.0, 20.0, 200.0)], 201.0), [(0.0, 20.0)]);
        // Nobody knows for which, but it does not fit
        assert_eq!(parts(&[(190.0, 240.0, 0.0)], 200.0), []);
        // Hardly any music would be left
        assert_eq!(parts(&[(0.0, 180.0, 200.0)], 200.0), []);
        // Too short to be worth a jump
        assert_eq!(parts(&[(50.0, 50.8, 200.0)], 200.0), []);
        assert_eq!(parts(&[(198.2, 199.0, 200.0)], 200.0), []);
        // The length is not known yet
        assert_eq!(parts(&[(0.0, 1.5, 0.0)], 0.0), []);
        // Several that are really one, right from the start and right to the end
        let marks = [(0.4, 20.0, 200.0), (10.0, 15.0, 200.0), (20.5, 30.0, 0.0)];
        assert_eq!(parts(&marks, 200.0), [(0.0, 30.0)]);
        assert_eq!(parts(&[(150.0, 199.5, 200.0)], 201.0), [(150.0, 201.0)]);
    }

    #[test]
    fn every_part_is_skipped_once() {
        let mut skips = skips();
        assert_eq!(skips.skip_at(0.0), Some(Skip::To(20.0)));
        // The player still reports from before, or could not go there
        assert_eq!(skips.skip_at(0.1), None);
        assert_eq!(skips.skip_at(20.0), None);
        assert_eq!(skips.next_part_after(20.0), Some(90.0));
        assert_eq!(skips.skip_at(90.05), Some(Skip::To(110.0)));
        assert_eq!(skips.skip_at(110.0), None);
        assert_eq!(skips.skip_at(180.02), Some(Skip::SongOver));
    }

    #[test]
    fn the_listener_hears_the_part_they_go_to() {
        let mut skips = skips();
        skips.choose(95.0);
        assert_eq!(skips.skip_at(95.0), None);
        assert_eq!(skips.skip_at(108.0), None);
        // The others are still left out, and so is this one when it comes around again
        assert_eq!(skips.skip_at(180.0), Some(Skip::SongOver));
        skips.choose(85.0);
        assert_eq!(skips.skip_at(85.0), None);
        assert_eq!(skips.skip_at(90.0), Some(Skip::To(110.0)));
    }

    #[test]
    fn a_song_starts_with_its_music() {
        assert_eq!(skips().start_at(0.0), 20.0);
        assert_eq!(skips().start_at(50.0), 50.0);
        let mut skips = skips();
        skips.choose(5.0);
        assert_eq!(skips.start_at(0.0), 0.0);
    }

    #[test]
    fn the_song_begins_at_its_first_music() {
        let skips = skips();
        assert_eq!(skips.music_start(), 20.0);
        assert_eq!(skips.played_at(100.0), 80.0);
        // The player may be a hair before the place it was sent to
        assert!(skips.played_at(19.99) < 0.0);
        assert_eq!(skips.played_at(5.0), 5.0);
    }

    #[tokio::test]
    async fn sponsorblock_is_not_told_the_video() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api/skipSegments", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let length = stream.read(&mut request).await.unwrap();
            let body = r#"[{"videoID":"e-ORhEE9VVg","segments":[{"segment":[0.0,12.5]}]}]"#;
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request[..length]).into_owned()
        });

        assert_eq!(
            fetch_from(&reqwest::Client::new(), &endpoint, VIDEO).await,
            Ok(vec![mark(0.0, 12.5, 0.0)])
        );
        let request = server.await.unwrap();
        assert!(
            request.starts_with("GET /api/skipSegments/037d8?category=music_offtopic "),
            "{request}"
        );
        assert!(!request.contains(VIDEO));
    }
}

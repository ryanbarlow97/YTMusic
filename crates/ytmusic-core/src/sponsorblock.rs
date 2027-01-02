//! Which parts of a video are not music, from the marks of the SponsorBlock community
//! (<https://sponsor.ajay.app>, CC BY-NC-SA 4.0).

use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

const API_URL: &str = "https://sponsor.ajay.app/api/skipSegments";
/// Lyrics wait for the answer.
const TIMEOUT: Duration = Duration::from_secs(4);
/// The fewest that the documentation of SponsorBlock asks for.
const HASH_CHARS: usize = 5;

/// Callers may only keep [`SponsorBlockResult::NoneFound`] as the answer that there are no
/// marks. After a [`SponsorBlockResult::TransientError`] they have to ask again.
#[derive(Debug, Clone, PartialEq)]
pub enum SponsorBlockResult {
    /// Sorted `(start_secs, end_secs)`, at least one.
    Segments(Vec<(f64, f64)>),
    NoneFound,
    TransientError(String),
}

#[derive(Debug, Deserialize)]
struct MarkedVideo {
    #[serde(rename = "videoID")]
    video_id: String,
    segments: Vec<Mark>,
}

#[derive(Debug, Deserialize)]
struct Mark {
    segment: [f64; 2],
    #[serde(rename = "actionType", default)]
    action_type: Option<String>,
}

/// Asks for the `music_offtopic` parts of a video. SponsorBlock is only told the first
/// characters of a hash, and answers with every video that it could be.
pub async fn fetch_sponsorblock_skips(
    client: &reqwest::Client,
    video_id: &str,
) -> SponsorBlockResult {
    fetch_from(client, API_URL, video_id).await
}

async fn fetch_from(
    client: &reqwest::Client,
    endpoint: &str,
    video_id: &str,
) -> SponsorBlockResult {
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
    match answer.await {
        Ok((status, body)) => parse_answer(status, &body, video_id),
        Err(error) => SponsorBlockResult::TransientError(format!("request failed: {error}")),
    }
}

fn parse_answer(status: u16, body: &str, video_id: &str) -> SponsorBlockResult {
    let videos: Vec<MarkedVideo> = match status {
        404 => return SponsorBlockResult::NoneFound,
        200 => match serde_json::from_str(body) {
            Ok(videos) => videos,
            Err(error) => {
                return SponsorBlockResult::TransientError(format!(
                    "invalid SponsorBlock JSON: {error}"
                ));
            }
        },
        other => return SponsorBlockResult::TransientError(format!("SponsorBlock HTTP {other}")),
    };
    let mut parts: Vec<(f64, f64)> = videos
        .into_iter()
        .filter(|video| video.video_id == video_id)
        .flat_map(|video| video.segments)
        .filter(|mark| {
            mark.action_type
                .as_deref()
                .is_none_or(|kind| kind.eq_ignore_ascii_case("skip"))
        })
        .map(|mark| (mark.segment[0], mark.segment[1]))
        .filter(|(start, end)| *start >= 0.0 && end > start)
        .collect();
    if parts.is_empty() {
        return SponsorBlockResult::NoneFound;
    }
    parts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    SponsorBlockResult::Segments(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &str = "e-ORhEE9VVg";

    #[test]
    fn only_the_marks_of_the_video_itself_count() {
        let body = r#"[
            {"videoID": "another0001", "segments": [{"segment": [0.0, 60.0], "actionType": "skip"}]},
            {"videoID": "e-ORhEE9VVg", "segments": [
                {"segment": [90.0, 110.5], "actionType": "skip"},
                {"segment": [45.0, 50.0], "actionType": "mute"},
                {"segment": [0.0, 18.25], "actionType": "skip"}
            ]}
        ]"#;
        assert_eq!(
            parse_answer(200, body, VIDEO),
            SponsorBlockResult::Segments(vec![(0.0, 18.25), (90.0, 110.5)])
        );
        assert_eq!(
            parse_answer(200, body, "E-ORhEE9VVg"),
            SponsorBlockResult::NoneFound
        );
    }

    #[test]
    fn only_a_real_answer_says_that_there_are_no_marks() {
        for (status, body) in [(404, ""), (200, "[]")] {
            assert_eq!(
                parse_answer(status, body, VIDEO),
                SponsorBlockResult::NoneFound
            );
        }
        for (status, body) in [(400, ""), (429, ""), (503, ""), (200, "<html>error</html>")] {
            assert!(matches!(
                parse_answer(status, body, VIDEO),
                SponsorBlockResult::TransientError(_)
            ));
        }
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
            SponsorBlockResult::Segments(vec![(0.0, 12.5)])
        );
        let request = server.await.unwrap();
        assert!(
            request.starts_with("GET /api/skipSegments/037d8?category=music_offtopic "),
            "{request}"
        );
        assert!(!request.contains(VIDEO));
    }
}

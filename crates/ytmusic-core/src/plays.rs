//! Tells YouTube what was played and for how long, which its own player does by itself. The history
//! there, the suggestions and the recap come from that.

use crate::error::{CoreError, CoreResult};
use crate::innertube::{ClientKind, InnertubeClient};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use std::borrow::Cow;
use url::Url;

/// A play that is in the history on YouTube.
#[derive(Debug, Clone)]
pub struct ReportedPlay {
    heard: Url,
    /// The same in all that is said about one play.
    nonce: String,
}

impl InnertubeClient {
    /// Puts a song into the history of the account. Requires sign-in.
    pub async fn report_play(&self, video_id: &str) -> CoreResult<ReportedPlay> {
        self.require_signed_in("keep a history")?;
        // YouTube wants to know which day's player this is
        let day = chrono::Utc::now().timestamp() / 86_400 - 1;
        let body = json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": { "contentPlaybackContext": { "signatureTimestamp": day } },
        });
        let answer = self
            .post_raw(ClientKind::WebRemix, "player", body, false)
            .await?;
        let nonce = nonce();
        let started = address(&answer, "videostatsPlaybackUrl")?;
        let heard = address(&answer, "videostatsWatchtimeUrl")?;
        self.tell(with(&started, &about(&nonce))).await?;
        Ok(ReportedPlay { heard, nonce })
    }

    /// Says that a play went on, both in seconds from its start.
    pub async fn report_heard(&self, play: &ReportedPlay, from: f64, to: f64) -> CoreResult<()> {
        self.require_signed_in("keep a history")?;
        let mut says = about(&play.nonce);
        says.extend([
            ("st", format!("{from:.3}")),
            ("et", format!("{to:.3}")),
            ("cmt", format!("{to:.3}")),
        ]);
        self.tell(with(&play.heard, &says)).await
    }

    async fn tell(&self, address: Url) -> CoreResult<()> {
        self.ensure_online()?;
        let client = ClientKind::WebRemix;
        let answer = self
            .identified(self.http_client().get(address))
            .header("User-Agent", client.user_agent())
            .header("Origin", client.origin())
            .header("Referer", client.referer())
            .header("Cookie", self.cookie_header().unwrap_or_default())
            .send()
            .await?;
        let status = answer.status();
        if status.is_success() {
            return Ok(());
        }
        Err(CoreError::Api {
            status: status.as_u16(),
            message: "YouTube did not take the play".to_owned(),
        })
    }
}

fn nonce() -> String {
    let mut nonce = URL_SAFE_NO_PAD.encode(uuid::Uuid::new_v4().as_bytes());
    nonce.truncate(16);
    nonce
}

fn about(nonce: &str) -> Vec<(&'static str, String)> {
    let client = ClientKind::WebRemix;
    vec![
        ("ver", "2".to_owned()),
        ("c", client.client_name().to_owned()),
        ("cver", client.client_version()),
        ("cpn", nonce.to_owned()),
    ]
}

/// Where YouTube wants to hear about it. The account's cookies go there, so it has to be YouTube.
fn address(answer: &Value, name: &str) -> CoreResult<Url> {
    answer["playbackTracking"][name]["baseUrl"]
        .as_str()
        .and_then(|address| Url::parse(address).ok())
        .filter(|address| address.scheme() == "https")
        .filter(|address| {
            let host = address.host_str().unwrap_or_default();
            host == "youtube.com" || host.ends_with(".youtube.com")
        })
        .ok_or_else(|| CoreError::Api {
            status: 200,
            message: "YouTube did not say where plays go".to_owned(),
        })
}

/// The address with these in place of what it says itself.
fn with(address: &Url, says: &[(&str, String)]) -> Url {
    let kept: Vec<(Cow<'_, str>, Cow<'_, str>)> = address
        .query_pairs()
        .filter(|(name, _)| says.iter().all(|(said, _)| said != name))
        .collect();
    let mut new = address.clone();
    new.query_pairs_mut()
        .clear()
        .extend_pairs(kept)
        .extend_pairs(says);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(address: &str) -> Value {
        json!({ "playbackTracking": { "videostatsPlaybackUrl": { "baseUrl": address } } })
    }

    #[test]
    fn plays_are_told_to_youtube_only() {
        let found = |url: &str| address(&answer(url), "videostatsPlaybackUrl").is_ok();
        assert!(found("https://s.youtube.com/api/stats/playback?docid=a"));
        assert!(!found("http://s.youtube.com/api/stats/playback?docid=a"));
        assert!(!found("https://notyoutube.com/api/stats/playback?docid=a"));
        assert!(!found("https://s.youtube.com.example.org/api?docid=a"));
        assert!(!found("nothing"));
        assert!(address(&json!({}), "videostatsPlaybackUrl").is_err());
    }

    #[test]
    fn what_is_said_replaces_what_the_address_says() {
        let given =
            Url::parse("https://s.youtube.com/api/stats/watchtime?docid=a%2Bb&ver=1&len=213")
                .unwrap();
        let says = [("ver", "2".to_owned()), ("st", "0.000".to_owned())];
        assert_eq!(
            with(&given, &says).as_str(),
            "https://s.youtube.com/api/stats/watchtime?docid=a%2Bb&len=213&ver=2&st=0.000"
        );
    }

    #[test]
    fn every_play_has_a_name_of_its_own() {
        let (one, other) = (nonce(), nonce());
        assert_eq!(one.len(), 16);
        assert_ne!(one, other);
    }

    #[tokio::test]
    async fn nothing_is_told_signed_out() {
        let client = InnertubeClient::new(None, false).unwrap();
        let answer = client.report_play("a").await;
        assert!(matches!(answer, Err(CoreError::AuthRequired(_))));
    }
}

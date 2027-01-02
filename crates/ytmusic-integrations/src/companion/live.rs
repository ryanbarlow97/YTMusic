//! The live side: as much of Socket.IO 5 over Engine.IO 4 as companions need to hear what changes.

use super::Shared;
use super::api::state_of;
use axum::Json;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

const PLACE: &str = "/api/v1/realtime";
const PING_EVERY: Duration = Duration::from_secs(25);
const PONG_WITHIN: Duration = Duration::from_secs(20);
/// As long as the other side is told to wait for a sign of life.
const TAKEN_WITHIN: Duration = PING_EVERY.saturating_add(PONG_WITHIN);
const LONGEST_WORD: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub(super) enum News {
    Playlist { event: &'static str, about: Value },
    Forgotten,
}

pub(super) async fn socket(
    State(shared): State<Arc<Shared>>,
    Query(asked): Query<HashMap<String, String>>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let asks_for = |name: &str| asked.get(name).map(String::as_str);
    let no = |code: u8, message: &str| {
        let why = json!({ "code": code, "message": message });
        (StatusCode::BAD_REQUEST, Json(why)).into_response()
    };
    if asks_for("transport") != Some("websocket") {
        return no(0, "Transport unknown");
    }
    if asks_for("EIO") != Some("4") {
        return no(5, "Unsupported protocol version");
    }
    match upgrade {
        Ok(upgrade) => upgrade
            .max_message_size(LONGEST_WORD)
            .max_frame_size(LONGEST_WORD)
            .on_upgrade(async |socket| {
                let mut stop = shared.stop.clone();
                tokio::select! {
                    () = talk(socket, shared) => {}
                    _ = stop.wait_for(|stop| *stop) => {}
                }
            }),
        Err(why) => why.into_response(),
    }
}

/// Whether the other side took it. Nothing else is heard or said until then, so at most one message waits. Its
/// size has no limit, as a long queue makes a long state.
async fn takes(socket: &mut WebSocket, message: Message) -> bool {
    let sent = tokio::time::timeout(TAKEN_WITHIN, socket.send(message)).await;
    matches!(sent, Ok(Ok(())))
}

async fn talk(mut socket: WebSocket, shared: Arc<Shared>) {
    let mut now = shared.now.clone();
    let mut news = shared.news.subscribe();
    // Whose token it came with, once it has asked to hear what changes
    let mut hears: Option<String> = None;
    let mut pings = tokio::time::interval(PING_EVERY);
    pings.reset();
    let mut has_answered = true;
    let hello = json!({
        "sid": super::random_hex::<10>(),
        "upgrades": [],
        "pingInterval": PING_EVERY.as_millis() as u64,
        "pingTimeout": PONG_WITHIN.as_millis() as u64,
        "maxPayload": LONGEST_WORD,
    });
    let mut words = vec![format!("0{hello}")];
    loop {
        for word in words.drain(..) {
            if !takes(&mut socket, Message::Text(word.into())).await {
                return;
            }
        }
        tokio::select! {
            said = socket.recv() => {
                let said = match said {
                    Some(Ok(Message::Text(said))) => said,
                    // The answer would be sent without this too, but nothing would wait for it
                    Some(Ok(Message::Ping(said))) => {
                        if !takes(&mut socket, Message::Pong(said)).await {
                            return;
                        }
                        continue;
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => continue,
                };
                match Said::of(&said) {
                    Said::Pong => has_answered = true,
                    Said::Join { place: PLACE, with } => {
                        let token = with["token"].as_str().unwrap_or_default();
                        hears = shared.knows(token);
                        if hears.is_some() {
                            now.mark_unchanged();
                            let hello = json!({ "sid": super::random_hex::<10>() });
                            words.push(format!("40{PLACE},{hello}"));
                        } else {
                            let why = json!({ "message": "Authentication not provided or invalid" });
                            words.push(format!("44{PLACE},{why}"));
                        }
                    }
                    // There is nothing at the main place, and YTMDesktop sends everyone away
                    Said::Join { place: "/", .. } => {
                        let hello = json!({ "sid": super::random_hex::<10>() });
                        words.extend([format!("40{hello}"), "41".to_owned()]);
                    }
                    Said::Join { place, .. } => {
                        let why = json!({ "message": "Invalid namespace" });
                        words.push(format!("44{place},{why}"));
                    }
                    Said::Leave { place: PLACE } => hears = None,
                    Said::Bye => return,
                    Said::Leave { .. } | Said::Other => {}
                }
            }
            _ = pings.tick() => {
                if !std::mem::take(&mut has_answered) {
                    return;
                }
                words.push("2".to_owned());
            }
            changed = now.changed(), if hears.is_some() => {
                if changed.is_err() {
                    return;
                }
                let state = state_of(&now.borrow_and_update());
                words.push(event("state-update", &state));
            }
            heard = news.recv() => match heard {
                Ok(News::Playlist { event: name, about }) if hears.is_some() => {
                    words.push(event(name, &about));
                }
                Ok(News::Forgotten) if hears.as_ref().is_some_and(|hash| !shared.has(hash)) => {
                    takes(&mut socket, Message::Text(format!("41{PLACE},").into())).await;
                    return;
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
        }
    }
}

fn event(name: &str, about: &Value) -> String {
    format!("42{PLACE},{}", json!([name, about]))
}

#[derive(Debug, PartialEq)]
enum Said<'a> {
    Pong,
    Join { place: &'a str, with: Value },
    Leave { place: &'a str },
    Bye,
    Other,
}

impl<'a> Said<'a> {
    fn of(said: &'a str) -> Self {
        let about = |rest: &'a str| match rest.split_once(',') {
            Some((place, with)) if place.starts_with('/') => (place, with),
            None if rest.starts_with('/') => (rest, ""),
            _ => ("/", rest),
        };
        if let Some(rest) = said.strip_prefix("40") {
            let (place, with) = about(rest);
            let with = serde_json::from_str(with).unwrap_or_default();
            Self::Join { place, with }
        } else if let Some(rest) = said.strip_prefix("41") {
            Self::Leave {
                place: about(rest).0,
            }
        } else {
            match said {
                "3" => Self::Pong,
                "1" => Self::Bye,
                _ => Self::Other,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_client_says_is_understood() {
        let with = json!({ "token": "a,b" });
        let place = PLACE;
        let join = r#"40/api/v1/realtime,{"token":"a,b"}"#;
        assert_eq!(Said::of(join), Said::Join { place, with });
        let with = Value::Null;
        assert_eq!(Said::of("40"), Said::Join { place: "/", with });
        assert_eq!(Said::of("41/api/v1/realtime,"), Said::Leave { place });
        assert_eq!(Said::of("41"), Said::Leave { place: "/" });
        assert_eq!(Said::of("3"), Said::Pong);
        assert_eq!(Said::of("1"), Said::Bye);
        assert_eq!(Said::of("42[\"hello\"]"), Said::Other);
        assert_eq!(Said::of(""), Said::Other);
    }
}

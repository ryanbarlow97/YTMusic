//! What the companion server says and understands: version 1 of YTMDesktop's API, so that apps made
//! for that work here too.

use crate::types::IntegrationEvent;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use ytmusic_core::{LikeStatus, PlaybackState, PlayerSnapshot, RepeatMode, VideoType, clock};

const VOLUME_STEP: f32 = 0.05;
const LONGEST_ID: usize = 128;

pub(super) fn state_of(now: &PlayerSnapshot) -> Value {
    let items = now.queue.iter().enumerate().map(|(at, item)| {
        json!({
            "videoId": item.track.id,
            "title": item.track.title,
            "author": item.track.author,
            "duration": clock(f64::from(item.track.duration_seconds)),
            "thumbnails": item.track.thumbnails,
            "selected": now.current_index == Some(at),
            "counterparts": null,
        })
    });
    let video = now.track.as_ref().map(|track| {
        let album = track.album.as_ref();
        json!({
            "id": track.id,
            "title": track.title,
            "author": track.author,
            "channelId": track.channel_id.as_deref().unwrap_or_default(),
            "album": album.map(|album| &album.text),
            "albumId": album.and_then(|album| album.browse.as_ref()).map(|album| &album.id),
            "likeStatus": match track.like_status {
                LikeStatus::Unknown => -1,
                LikeStatus::Dislike => 0,
                LikeStatus::Indifferent => 1,
                LikeStatus::Like => 2,
            },
            "thumbnails": track.thumbnails,
            "durationSeconds": length_of(now),
            "isLive": track.is_live,
            "videoType": match track.video_type {
                VideoType::Unknown => -1,
                VideoType::MusicAudio => 0,
                VideoType::MusicVideo => 1,
                VideoType::MusicUploaded => 2,
                VideoType::PodcastEpisode => 3,
            },
            "metadataFilled": true,
        })
    });
    let of_track = now
        .track
        .as_ref()
        .and_then(|track| track.playlist_id.as_ref());
    json!({
        "player": {
            "trackState": match now.state {
                PlaybackState::Stopped => -1,
                PlaybackState::Paused => 0,
                PlaybackState::Playing => 1,
                PlaybackState::Loading | PlaybackState::Buffering => 2,
            },
            "videoProgress": Some(now.position_secs).filter(|at| at.is_finite()).unwrap_or(0.0).max(0.0),
            "volume": (now.volume.clamp(0.0, 1.0) * 100.0).round() as u8,
            "muted": now.muted,
            "adPlaying": false,
            "queue": {
                "autoplay": false,
                "items": items.collect::<Vec<_>>(),
                "automixItems": [],
                "isGenerating": false,
                "isInfinite": false,
                "repeatMode": match now.repeat {
                    RepeatMode::None => 0,
                    RepeatMode::All => 1,
                    RepeatMode::One => 2,
                },
                "selectedItemIndex": now.current_index.map_or(-1, |at| at as i64),
                "shuffleEnabled": now.shuffle,
            },
        },
        "video": video,
        "playlistId": now.playlist_id.as_ref().or(of_track),
    })
}

fn length_of(now: &PlayerSnapshot) -> u32 {
    let known = now.track.as_ref().map_or(0, |track| track.duration_seconds);
    match known {
        0 if now.duration_secs.is_finite() => now.duration_secs.max(0.0).round() as u32,
        known => known,
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "command", content = "data")]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(super) enum Command {
    PlayPause,
    Play,
    Pause,
    VolumeUp,
    VolumeDown,
    /// From 0 to 100.
    SetVolume(f64),
    Mute,
    Unmute,
    /// In seconds.
    SeekTo(f64),
    Next,
    Previous,
    RepeatMode(i64),
    Shuffle,
    PlayQueueIndex(usize),
    ChangeVideo {
        video_id: Option<String>,
        playlist_id: Option<String>,
    },
    ToggleLike,
    ToggleDislike,
    QueueAdd {
        video_id: Option<String>,
        playlist_id: Option<String>,
        index: usize,
    },
    QueueRemove(usize),
    QueueMove {
        from_index: usize,
        to_index: usize,
    },
}

impl Command {
    /// What the app has to do for it, or nothing if it is like that already.
    pub(super) fn event(self, now: &PlayerSnapshot) -> Result<Option<IntegrationEvent>, Refusal> {
        let in_queue = |at: usize| match at {
            at if at < now.queue.len() => Ok(at),
            at => Err(Refusal::NoSuchPlace(at)),
        };
        Ok(Some(match self {
            Self::PlayPause => IntegrationEvent::TogglePlayPause,
            Self::Play => IntegrationEvent::Play,
            Self::Pause => IntegrationEvent::Pause,
            Self::VolumeUp => IntegrationEvent::VolumeDelta(VOLUME_STEP),
            Self::VolumeDown => IntegrationEvent::VolumeDelta(-VOLUME_STEP),
            Self::SetVolume(volume) if (0.0..=100.0).contains(&volume) => {
                IntegrationEvent::SetVolume(volume as f32 / 100.0)
            }
            Self::SetVolume(volume) => return Err(Refusal::NoSuchVolume(volume)),
            Self::Mute if now.muted => return Ok(None),
            Self::Unmute if !now.muted => return Ok(None),
            Self::Mute | Self::Unmute => IntegrationEvent::ToggleMute,
            Self::SeekTo(at) => {
                let end = now.track.as_ref().map(|_| f64::from(length_of(now)));
                if !(at >= 0.0 && end.is_none_or(|end| at <= end)) {
                    return Err(Refusal::NoSuchPosition(at));
                }
                IntegrationEvent::SeekTo(at)
            }
            Self::Next => IntegrationEvent::Next,
            Self::Previous => IntegrationEvent::Previous,
            Self::RepeatMode(0) => IntegrationEvent::SetRepeat(RepeatMode::None),
            Self::RepeatMode(1) => IntegrationEvent::SetRepeat(RepeatMode::All),
            Self::RepeatMode(2) => IntegrationEvent::SetRepeat(RepeatMode::One),
            Self::RepeatMode(other) => return Err(Refusal::NoSuchRepeatMode(other)),
            Self::Shuffle => IntegrationEvent::ToggleShuffle,
            Self::PlayQueueIndex(at) => IntegrationEvent::PlayQueueIndex(in_queue(at)?),
            Self::ChangeVideo {
                video_id,
                playlist_id,
            } => {
                let video_id = id(video_id).ok_or(Refusal::NothingToPlay)?;
                let playlist_id = id(playlist_id).ok_or(Refusal::NothingToPlay)?;
                if video_id.is_none() && playlist_id.is_none() {
                    return Err(Refusal::NothingToPlay);
                }
                IntegrationEvent::PlayVideo {
                    video_id,
                    playlist_id,
                }
            }
            Self::ToggleLike => IntegrationEvent::ToggleLike,
            Self::ToggleDislike => IntegrationEvent::ToggleDislike,
            Self::QueueAdd {
                video_id,
                playlist_id,
                index,
            } => {
                let video_id = id(video_id).ok_or(Refusal::NothingToAdd)?;
                let playlist_id = id(playlist_id).ok_or(Refusal::NothingToAdd)?;
                if video_id.is_some() == playlist_id.is_some() {
                    return Err(Refusal::NothingToAdd);
                }
                if index > now.queue.len() {
                    return Err(Refusal::NoSuchPlace(index));
                }
                IntegrationEvent::QueueAdd {
                    video_id,
                    playlist_id,
                    index,
                }
            }
            Self::QueueRemove(at) => IntegrationEvent::QueueRemove(in_queue(at)?),
            Self::QueueMove {
                from_index,
                to_index,
            } => IntegrationEvent::QueueMove {
                from: in_queue(from_index)?,
                to: in_queue(to_index)?,
            },
        }))
    }
}

/// `None` if it isn't an id that YouTube could have given.
fn id(given: Option<String>) -> Option<Option<String>> {
    let is_one = |id: &String| {
        let mut letters = id.chars();
        id.len() <= LONGEST_ID && letters.all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let given = given.filter(|id| !id.is_empty());
    match given {
        Some(id) if !is_one(&id) => None,
        given => Some(given),
    }
}

/// Apps go by the codes in here, so these are YTMDesktop's.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Refusal {
    NotUnderstood(String),
    NoSuchVolume(f64),
    NoSuchRepeatMode(i64),
    NoSuchPosition(f64),
    NoSuchPlace(usize),
    NothingToPlay,
    NothingToAdd,
    NotAccepting,
    WrongCode,
    NoCodeLeft,
    NotAllowed,
    TooManyAsk,
    AppIsGone,
}

impl Refusal {
    fn parts(&self) -> (StatusCode, &'static str, String) {
        let bad = StatusCode::BAD_REQUEST;
        match self {
            Self::NotUnderstood(why) => (bad, "FST_ERR_VALIDATION", why.clone()),
            Self::NoSuchVolume(volume) => (
                bad,
                "INVALID_VOLUME",
                format!("The volume goes from 0 to 100, not to {volume}"),
            ),
            Self::NoSuchRepeatMode(mode) => (
                bad,
                "INVALID_REPEAT_MODE",
                format!("There is no repeat mode {mode}"),
            ),
            Self::NoSuchPosition(at) => (
                bad,
                "INVALID_SEEK_POSITION",
                format!("The song has no position {at}"),
            ),
            Self::NoSuchPlace(at) => (
                bad,
                "INVALID_QUEUE_INDEX",
                format!("The queue has no place {at}"),
            ),
            Self::NothingToPlay => (
                bad,
                "INVALID_CHANGE_REQUEST",
                "It takes a videoId, a playlistId or both".to_owned(),
            ),
            Self::NothingToAdd => (
                bad,
                "INVALID_QUEUE_ADD_REQUEST",
                "It takes a videoId or a playlistId".to_owned(),
            ),
            Self::NotAccepting => (
                StatusCode::FORBIDDEN,
                "AUTHORIZATION_DISABLED",
                "New companions are not accepted now".to_owned(),
            ),
            Self::WrongCode => (
                bad,
                "AUTHORIZATION_INVALID",
                "The code is wrong or too old".to_owned(),
            ),
            Self::NoCodeLeft => (
                StatusCode::GATEWAY_TIMEOUT,
                "AUTHORIZATION_TIME_OUT",
                "There is no code to give".to_owned(),
            ),
            Self::NotAllowed => (
                StatusCode::FORBIDDEN,
                "AUTHORIZATION_DENIED",
                "The listener did not allow it".to_owned(),
            ),
            Self::TooManyAsk => (
                StatusCode::SERVICE_UNAVAILABLE,
                "AUTHORIZATION_TOO_MANY",
                "Too many companions are asking at once".to_owned(),
            ),
            Self::AppIsGone => (
                StatusCode::SERVICE_UNAVAILABLE,
                // Spelt like this there too
                "YOUTUBE_MUSIC_UNVAILABLE",
                "The player is closing".to_owned(),
            ),
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, code, message) = self.parts();
        let body = json!({
            "statusCode": status.as_u16(),
            "code": code,
            "error": status.canonical_reason(),
            "message": message,
        });
        (status, Json(body)).into_response()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ytmusic_core::{BrowseTarget, Link, QueueItem, Track};

    pub(in crate::companion) fn playing() -> PlayerSnapshot {
        let track = Track {
            id: "MV_3Dpw-BRY".to_owned(),
            title: "Nightcall".to_owned(),
            author: "Kavinsky".to_owned(),
            album: Some(Link {
                text: "OutRun".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_1".to_owned(),
                    params: None,
                    kind: None,
                }),
            }),
            artists: Vec::new(),
            channel_id: None,
            thumbnails: Vec::new(),
            is_live: false,
            playlist_id: None,
            duration_seconds: 256,
            like_status: LikeStatus::Like,
            video_type: VideoType::MusicVideo,
            local_path: Some("/home/me/song.opus".to_owned()),
            local_cover_path: Some("/home/me/cover.jpg".to_owned()),
        };
        PlayerSnapshot {
            track: Some(track.clone()),
            state: PlaybackState::Playing,
            position_secs: 12.5,
            volume: 0.655,
            repeat: RepeatMode::One,
            queue: vec![QueueItem {
                track,
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }],
            current_index: Some(0),
            ..PlayerSnapshot::default()
        }
    }

    #[test]
    fn the_state_has_the_shape_apps_know() {
        let state = state_of(&playing());
        assert_eq!(state["player"]["trackState"], 1);
        assert_eq!(state["player"]["volume"], 66);
        assert_eq!(state["player"]["videoProgress"], 12.5);
        assert_eq!(state["player"]["queue"]["repeatMode"], 2);
        assert_eq!(state["player"]["queue"]["selectedItemIndex"], 0);
        assert_eq!(state["player"]["queue"]["items"][0]["duration"], "4:16");
        assert_eq!(state["player"]["queue"]["items"][0]["selected"], true);
        assert_eq!(state["video"]["albumId"], "MPREb_1");
        assert_eq!(state["video"]["likeStatus"], 2);
        assert_eq!(state["video"]["videoType"], 1);
        assert_eq!(state["video"]["durationSeconds"], 256);
        assert!(!state.to_string().contains("/home/me"));

        let nothing = state_of(&PlayerSnapshot::default());
        assert_eq!(nothing["player"]["trackState"], -1);
        assert_eq!(nothing["player"]["queue"]["selectedItemIndex"], -1);
        assert!(nothing["video"].is_null() && nothing["playlistId"].is_null());
    }

    #[test]
    fn commands_do_what_they_say() {
        let mut now = playing();
        let ask = |command: Value| {
            let command: Command = serde_json::from_value(command).unwrap();
            command.event(&now).map(|event| format!("{event:?}"))
        };
        for (command, event) in [
            (json!({ "command": "playPause" }), "Some(TogglePlayPause)"),
            (json!({ "command": "next", "data": null }), "Some(Next)"),
            (json!({ "command": "unmute" }), "None"),
            (json!({ "command": "mute" }), "Some(ToggleMute)"),
            (
                json!({ "command": "setVolume", "data": 50 }),
                "Some(SetVolume(0.5))",
            ),
            (
                json!({ "command": "seekTo", "data": 30 }),
                "Some(SeekTo(30.0))",
            ),
            (
                json!({ "command": "repeatMode", "data": 1 }),
                "Some(SetRepeat(All))",
            ),
            (
                json!({ "command": "changeVideo", "data": { "playlistId": "PL1" } }),
                "Some(PlayVideo { video_id: None, playlist_id: Some(\"PL1\") })",
            ),
            (
                json!({ "command": "queueAdd", "data": { "videoId": "abc", "index": 1 } }),
                "Some(QueueAdd { video_id: Some(\"abc\"), playlist_id: None, index: 1 })",
            ),
            (
                json!({ "command": "queueMove", "data": { "fromIndex": 0, "toIndex": 0 } }),
                "Some(QueueMove { from: 0, to: 0 })",
            ),
        ] {
            assert_eq!(ask(command).as_deref(), Ok(event));
        }
        for (command, code) in [
            (
                json!({ "command": "setVolume", "data": 101 }),
                "INVALID_VOLUME",
            ),
            (
                json!({ "command": "seekTo", "data": 257 }),
                "INVALID_SEEK_POSITION",
            ),
            (
                json!({ "command": "repeatMode", "data": -1 }),
                "INVALID_REPEAT_MODE",
            ),
            (
                json!({ "command": "playQueueIndex", "data": 1 }),
                "INVALID_QUEUE_INDEX",
            ),
            (
                json!({ "command": "changeVideo", "data": {} }),
                "INVALID_CHANGE_REQUEST",
            ),
            (
                json!({ "command": "changeVideo", "data": { "videoId": "../etc" } }),
                "INVALID_CHANGE_REQUEST",
            ),
            (
                json!({ "command": "queueAdd", "data": { "videoId": "a", "playlistId": "b", "index": 0 } }),
                "INVALID_QUEUE_ADD_REQUEST",
            ),
            (
                json!({ "command": "queueRemove", "data": 1 }),
                "INVALID_QUEUE_INDEX",
            ),
        ] {
            assert_eq!(ask(command).unwrap_err().parts().1, code);
        }
        now.muted = true;
        assert!(Command::Mute.event(&now).unwrap().is_none());
        assert!(serde_json::from_value::<Command>(json!({ "command": "explode" })).is_err());
    }
}

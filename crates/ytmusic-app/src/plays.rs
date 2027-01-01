//! Passes on to YouTube what is played, for [`ytmusic_core::plays`].

use std::cell::Cell;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use ytmusic_core::{InnertubeClient, ReportedPlay};

/// YouTube's own player speaks up about as often.
const STEP_SECS: f64 = 40.0;

pub struct PlayReports {
    to: UnboundedSender<Heard>,
    /// The play that was told about last, and how much of it.
    told: Cell<Option<(i64, f64)>>,
}

struct Heard {
    play: i64,
    video_id: String,
    secs: f64,
}

impl PlayReports {
    pub fn new(client: InnertubeClient) -> Self {
        let (to, heard) = unbounded_channel();
        tokio::spawn(pass_on(client, heard));
        Self {
            to,
            told: Cell::new(None),
        }
    }

    /// So much of this play was heard until now. May be called as often as one likes.
    pub fn heard(&self, play: i64, video_id: &str, secs: f64, is_over: bool) {
        if !is_worth_telling(self.told.get(), play, secs, is_over) {
            return;
        }
        self.told.set(Some((play, secs)));
        let video_id = video_id.to_owned();
        let _ = self.to.send(Heard {
            play,
            video_id,
            secs,
        });
    }
}

fn is_worth_telling(told: Option<(i64, f64)>, play: i64, secs: f64, is_over: bool) -> bool {
    match told.filter(|(told, _)| *told == play) {
        Some((_, before)) => secs - before >= if is_over { 1.0 } else { STEP_SECS },
        None => true,
    }
}

async fn pass_on(client: InnertubeClient, mut all: UnboundedReceiver<Heard>) {
    // The play, whose it is, what YouTube calls it and how much of it was told
    let mut current: Option<(i64, u64, ReportedPlay, f64)> = None;
    while let Some(Heard {
        play,
        video_id,
        secs,
    }) = all.recv().await
    {
        tracing::debug!(play, video_id, secs, "heard");
        if !client.is_signed_in() || client.is_offline() {
            continue;
        }
        let known = current.take().filter(|(known, ..)| *known == play);
        let session = client.session();
        let (_, whose, reported, from) = match known {
            Some(known) => known,
            None => match client.report_play(&video_id).await {
                Ok(reported) => (play, session, reported, 0.0),
                Err(reason) => {
                    tracing::info!("YouTube was not told about a play: {reason}");
                    continue;
                }
            },
        };
        // The rest of a play is nothing to an account that was switched to
        if whose != session {
            current = Some((play, whose, reported, from));
            continue;
        }
        let until = match client.report_heard(&reported, from, secs).await {
            Ok(()) => secs,
            Err(reason) => {
                tracing::info!("YouTube was not told how long a play was: {reason}");
                from
            }
        };
        current = Some((play, whose, reported, until));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_hears_of_a_play_now_and_then_and_at_its_end() {
        assert!(is_worth_telling(None, 7, 20.0, false));
        assert!(is_worth_telling(Some((6, 200.0)), 7, 20.0, false));
        assert!(!is_worth_telling(Some((7, 20.0)), 7, 45.0, false));
        assert!(is_worth_telling(Some((7, 20.0)), 7, 60.0, false));
        assert!(is_worth_telling(Some((7, 20.0)), 7, 45.0, true));
        assert!(!is_worth_telling(Some((7, 45.0)), 7, 45.0, true));
    }
}

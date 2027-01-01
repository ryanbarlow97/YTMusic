//! Desktops that show how far a song is listen for what Unity's launcher took.

use super::{STEPS, Seen};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use zbus::blocking::Connection;
use zbus::zvariant::Value;

#[derive(Debug)]
pub struct Place {
    wanted: Sender<Option<u8>>,
}

impl Place {
    pub fn new() -> Self {
        let (wanted, changes) = channel();
        let thread = std::thread::Builder::new().name("taskbar".to_owned());
        if let Err(reason) = thread.spawn(move || follow(&changes)) {
            tracing::warn!("The taskbar shows no progress: {reason}");
        }
        Self { wanted }
    }

    pub fn show(&mut self, seen: Seen) {
        let _ = self.wanted.send(seen.share);
    }
}

fn follow(changes: &Receiver<Option<u8>>) {
    let mut desktop: Option<Connection> = None;
    while let Ok(mut wanted) = changes.recv() {
        // Only the last of several counts
        while let Ok(later) = changes.try_recv() {
            wanted = later;
        }
        if desktop.is_none() {
            desktop = Connection::session().ok();
        }
        let Some(desktop) = desktop.as_ref() else {
            continue;
        };
        let share = f64::from(wanted.unwrap_or(0)) / STEPS;
        let looks = HashMap::from([
            ("progress", Value::from(share)),
            ("progress-visible", Value::from(wanted.is_some())),
        ]);
        let told = desktop.emit_signal(
            None::<&str>,
            "/com/canonical/unity/launcherentry/ytmusic",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &("application://ytmusic.desktop", looks),
        );
        if let Err(reason) = told {
            tracing::debug!("The taskbar was not told: {reason}");
        }
    }
}

/// Needs a bus of its own: `dbus-run-session -- cargo test -p ytmusic-integrations -- --ignored desktop`
#[cfg(test)]
mod tests {
    use super::*;
    use zbus::blocking::MessageIterator;
    use zbus::zvariant::OwnedValue;

    #[test]
    #[ignore = "needs a session bus"]
    fn the_desktop_hears_how_far_the_song_is() {
        let desktop = Connection::session().expect("a bus");
        let rule = "type='signal',interface='com.canonical.Unity.LauncherEntry'";
        let rule = zbus::MatchRule::try_from(rule).expect("a rule");
        let mut heard = MessageIterator::for_match_rule(rule, &desktop, None).expect("to listen");
        let mut next = || {
            let message = heard.next().expect("a signal").expect("a whole one");
            let body = message.body();
            let (app, looks): (String, HashMap<String, OwnedValue>) =
                body.deserialize().expect("its parts");
            assert_eq!(app, "application://ytmusic.desktop");
            let share = f64::try_from(looks["progress"].clone()).expect("a number");
            let is_seen = bool::try_from(looks["progress-visible"].clone()).expect("a yes or no");
            (share, is_seen)
        };

        let mut taskbar = Place::new();
        let share = Some(50);
        taskbar.show(Seen {
            share,
            ..Seen::default()
        });
        assert_eq!(next(), (0.25, true));
        taskbar.show(Seen::default());
        assert_eq!(next(), (0.0, false));
    }
}

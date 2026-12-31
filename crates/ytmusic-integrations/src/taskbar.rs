//! How far the song is, on the app's button in the taskbar. Desktops that show it listen for what Unity's
//! launcher took.

use std::sync::mpsc::{Receiver, Sender, channel};

/// In so many steps, as a taskbar has no room to show more.
const STEPS: f64 = 200.0;

#[derive(Debug)]
pub struct Taskbar {
    wanted: Sender<Option<u8>>,
    now: Option<u8>,
}

impl Taskbar {
    pub fn new() -> Self {
        let (wanted, changes) = channel();
        let thread = std::thread::Builder::new().name("taskbar".to_owned());
        if let Err(reason) = thread.spawn(move || follow(&changes)) {
            tracing::warn!("The taskbar shows no progress: {reason}");
        }
        Self { wanted, now: None }
    }

    /// From 0 to 1, or nothing at all.
    pub fn show(&mut self, share: Option<f64>) {
        let share = share.filter(|share| share.is_finite());
        let wanted = share.map(|share| (share.clamp(0.0, 1.0) * STEPS) as u8);
        if wanted != self.now {
            self.now = wanted;
            let _ = self.wanted.send(wanted);
        }
    }
}

impl Default for Taskbar {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "linux")]
fn follow(changes: &Receiver<Option<u8>>) {
    use std::collections::HashMap;
    use zbus::blocking::Connection;
    use zbus::zvariant::Value;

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

#[cfg(not(target_os = "linux"))]
fn follow(changes: &Receiver<Option<u8>>) {
    while changes.recv().is_ok() {}
}

/// Needs a bus of its own: `dbus-run-session -- cargo test -p ytmusic-integrations -- --ignored desktop`
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use zbus::blocking::{Connection, MessageIterator};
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

        let mut taskbar = Taskbar::new();
        taskbar.show(Some(0.25));
        assert_eq!(next(), (0.25, true));
        taskbar.show(None);
        assert_eq!(next(), (0.0, false));
    }
}

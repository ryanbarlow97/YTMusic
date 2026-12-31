//! Keeps the computer awake while music plays, and the screen on while a video does, as browsers do.

/// What must not go to sleep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Keep {
    #[default]
    Nothing,
    Computer,
    Screen,
}

/// Asks the desktop for it. Without one, nothing happens.
#[derive(Debug)]
pub struct Awake {
    wanted: std::sync::mpsc::Sender<Keep>,
    now: Keep,
}

impl Awake {
    pub fn new() -> Self {
        let (wanted, changes) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("awake".to_owned());
        let started = thread.spawn(move || follow(&changes));
        if let Err(reason) = started {
            tracing::warn!("Nothing keeps the computer awake: {reason}");
        }
        Self {
            wanted,
            now: Keep::Nothing,
        }
    }

    pub fn keep(&mut self, wanted: Keep) {
        if wanted != self.now {
            self.now = wanted;
            let _ = self.wanted.send(wanted);
        }
    }
}

impl Default for Awake {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "linux")]
fn follow(changes: &std::sync::mpsc::Receiver<Keep>) {
    use zbus::blocking::Connection;

    /// Where a desktop takes such a wish. It hands out a number to take it back with.
    struct Place {
        name: &'static str,
        path: &'static str,
    }
    const COMPUTER: Place = Place {
        name: "org.freedesktop.PowerManagement.Inhibit",
        path: "/org/freedesktop/PowerManagement/Inhibit",
    };
    const SCREEN: Place = Place {
        name: "org.freedesktop.ScreenSaver",
        path: "/org/freedesktop/ScreenSaver",
    };

    let ask = |desktop: &Connection, place: &Place| -> zbus::Result<u32> {
        let why = ("YTMusic", "Playing");
        let answer = desktop.call_method(
            Some(place.name),
            place.path,
            Some(place.name),
            "Inhibit",
            &why,
        )?;
        answer.body().deserialize()
    };

    let mut desktop: Option<Connection> = None;
    let mut held: Option<(&Place, u32)> = None;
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
        if let Some((place, number)) = held.take() {
            let given = desktop.call_method(
                Some(place.name),
                place.path,
                Some(place.name),
                "UnInhibit",
                &number,
            );
            if let Err(reason) = given {
                tracing::debug!("The desktop was not told to rest again: {reason}");
            }
        }
        let place = match wanted {
            Keep::Nothing => continue,
            Keep::Computer => &COMPUTER,
            Keep::Screen => &SCREEN,
        };
        match ask(desktop, place) {
            Ok(number) => held = Some((place, number)),
            Err(reason) => tracing::debug!("The desktop does not stay awake: {reason}"),
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn follow(changes: &std::sync::mpsc::Receiver<Keep>) {
    while changes.recv().is_ok() {}
}

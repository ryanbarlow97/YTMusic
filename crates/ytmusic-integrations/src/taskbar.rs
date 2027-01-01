//! How far the song is, on the app's button in the taskbar or the dock. On Windows there are buttons to
//! control it as well.

#[cfg_attr(target_os = "linux", path = "taskbar/linux.rs")]
#[cfg_attr(target_os = "windows", path = "taskbar/windows.rs")]
#[cfg_attr(target_os = "macos", path = "taskbar/macos.rs")]
mod place;

use crate::types::IntegrationEvent;
use place::Place;
use tokio::sync::mpsc::UnboundedSender;

/// In so many steps, as a taskbar has no room to show more.
const STEPS: f64 = 200.0;

/// What the taskbar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Seen {
    /// Of all steps, or nothing at all.
    share: Option<u8>,
    is_playing: bool,
    has_song: bool,
}

/// Belongs to the thread that has the windows.
#[derive(Debug)]
pub struct Taskbar {
    place: Place,
    now: Seen,
}

impl Taskbar {
    /// What the buttons ask for goes to `events`.
    #[cfg_attr(not(windows), expect(unused_variables))]
    pub fn new(events: UnboundedSender<IntegrationEvent>) -> Self {
        #[cfg(windows)]
        let place = Place::new(events);
        #[cfg(not(windows))]
        let place = Place::new();
        Self {
            place,
            now: Seen::default(),
        }
    }

    /// The main window, each time there is a new one.
    #[cfg(windows)]
    pub fn belongs_to(&mut self, window: isize) {
        self.place.belongs_to(window, self.now);
    }

    /// How much of the song has played, from 0 to 1.
    pub fn show(&mut self, share: Option<f64>, is_playing: bool, has_song: bool) {
        let share = share.filter(|share| share.is_finite());
        let now = Seen {
            share: share.map(|share| (share.clamp(0.0, 1.0) * STEPS) as u8),
            is_playing,
            has_song,
        };
        if now != self.now {
            self.now = now;
            self.place.show(now);
        }
    }
}

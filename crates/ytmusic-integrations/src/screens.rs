//! Brings a window back that opened where no screen is any more, such as after a monitor was unplugged.

#[cfg(target_os = "macos")]
pub use macos::bring_back;
#[cfg(windows)]
pub use windows::bring_back;

/// What has to be seen of a window to take hold of it: so much of its width, so far below its upper edge.
/// In units of the system, without the scaling.
const WIDTH: f64 = 64.0;
const DEPTH: f64 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Area {
    /// Whether enough of the window is on this screen.
    fn has_hold_of(self, window: Self) -> bool {
        let seen = window.right.min(self.right) - window.left.max(self.left);
        seen >= WIDTH && (self.top..self.bottom).contains(&(window.top + DEPTH))
    }

    /// Where the upper left corner goes for this screen to show the whole window, or as much as fits.
    fn place_for(self, window: Self) -> (f64, f64) {
        let across = self.right - (window.right - window.left);
        let down = self.bottom - (window.bottom - window.top);
        (
            window.left.min(across).max(self.left),
            window.top.min(down).max(self.top),
        )
    }
}

#[cfg(windows)]
mod windows {
    use super::{Area, DEPTH};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };
    use windows::core::Result;

    impl From<RECT> for Area {
        fn from(rect: RECT) -> Self {
            Self {
                left: rect.left.into(),
                top: rect.top.into(),
                right: rect.right.into(),
                bottom: rect.bottom.into(),
            }
        }
    }

    /// Whether the window had to be moved.
    pub fn bring_back(window: isize) -> bool {
        try_to(HWND(window as *mut _)).unwrap_or_else(|why| {
            tracing::warn!("nobody knows whether the window is on a screen: {why}");
            false
        })
    }

    fn try_to(window: HWND) -> Result<bool> {
        let mut at = RECT::default();
        let mut screen = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..MONITORINFO::default()
        };
        // SAFETY: all of them only fill in what they are given, and turn down a window that is gone
        unsafe {
            // Minimised ones are far outside, and come back from there by themselves
            if IsIconic(window).as_bool() {
                return Ok(false);
            }
            GetWindowRect(window, &mut at)?;
            // Most of the window may be on the screen below
            let top = at.top + DEPTH as i32;
            let row = RECT {
                top,
                bottom: top + 1,
                ..at
            };
            let nearest = MonitorFromRect(&row, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(nearest, &mut screen).ok()?;
            let screen = Area::from(screen.rcWork);
            if screen.has_hold_of(at.into()) {
                return Ok(false);
            }
            // The second time with the size that it takes on if that screen has another scaling
            for _ in 0..2 {
                GetWindowRect(window, &mut at)?;
                let (x, y) = screen.place_for(at.into());
                let only_move = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(window, None, x as i32, y as i32, 0, 0, only_move)?;
            }
        }
        Ok(true)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };
        use windows::core::w;

        #[test]
        fn a_window_far_out_comes_back_once() {
            // SAFETY: this thread makes the window and takes it away again
            unsafe {
                let kind = w!("STATIC");
                let (style, at, size) = (WS_POPUP, 30_000, 320);
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    kind,
                    None,
                    style,
                    at,
                    at,
                    size,
                    size,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                assert!(bring_back(window.0 as isize));
                assert!(!bring_back(window.0 as isize));
                let mut rect = RECT::default();
                GetWindowRect(window, &mut rect).unwrap();
                assert!(rect.left < at && rect.right - rect.left == size);
                DestroyWindow(window).unwrap();
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::Area;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSApplication, NSScreen, NSWindow};
    use objc2_foundation::{NSPoint, NSRect};

    /// macOS counts upwards.
    impl From<NSRect> for Area {
        fn from(rect: NSRect) -> Self {
            Self {
                left: rect.origin.x,
                top: -rect.origin.y - rect.size.height,
                right: rect.origin.x + rect.size.width,
                bottom: -rect.origin.y,
            }
        }
    }

    /// Whether the window had to be moved. It is found by its view.
    pub fn bring_back(view: isize) -> bool {
        let Some(main) = MainThreadMarker::new() else {
            return false;
        };
        let has_view = |window: &NSWindow| {
            let content = window.contentView();
            content.is_some_and(|content| Retained::as_ptr(&content) as isize == view)
        };
        let windows = NSApplication::sharedApplication(main).windows();
        let Some(window) = windows.iter().find(|window| has_view(window)) else {
            return false;
        };
        let frame = window.frame();
        let has_hold =
            |screen: &NSScreen| Area::from(screen.visibleFrame()).has_hold_of(frame.into());
        if NSScreen::screens(main)
            .iter()
            .any(|screen| has_hold(&screen))
        {
            return false;
        }
        let Some(screen) = window.screen().or_else(|| NSScreen::mainScreen(main)) else {
            return false;
        };
        let (x, y) = Area::from(screen.visibleFrame()).place_for(frame.into());
        window.setFrameOrigin(NSPoint::new(x, -y - frame.size.height));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1920 by 1080, with a taskbar of 40 below.
    const SCREEN: Area = at(0.0, 0.0, 1920.0, 1040.0);

    const fn at(left: f64, top: f64, width: f64, height: f64) -> Area {
        Area {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn a_window_counts_as_lost_when_too_little_of_its_upper_edge_is_seen() {
        for (window, is_held) in [
            (at(100.0, 100.0, 320.0, 320.0), true),
            (at(1856.0, 100.0, 320.0, 320.0), true),
            (at(1857.0, 100.0, 320.0, 320.0), false),
            (at(-256.0, 100.0, 320.0, 320.0), true),
            (at(-257.0, 100.0, 320.0, 320.0), false),
            // Behind the taskbar, and above the screen with its lower part still seen
            (at(100.0, 1015.0, 320.0, 320.0), true),
            (at(100.0, 1016.0, 320.0, 320.0), false),
            (at(100.0, -100.0, 320.0, 320.0), false),
            // Maximised windows begin a little above
            (at(-8.0, -8.0, 1936.0, 1056.0), true),
        ] {
            assert_eq!(SCREEN.has_hold_of(window), is_held, "{window:?}");
        }
    }

    #[test]
    fn a_lost_window_goes_to_the_nearest_place_that_shows_all_of_it() {
        let left = at(-1280.0, -200.0, 1280.0, 1000.0);
        for (screen, window, place) in [
            (SCREEN, at(2400.0, 300.0, 320.0, 320.0), (1600.0, 300.0)),
            (SCREEN, at(-900.0, -900.0, 320.0, 320.0), (0.0, 0.0)),
            (left, at(-3000.0, 5000.0, 320.0, 320.0), (-1280.0, 480.0)),
            // Larger than the screen
            (SCREEN, at(2400.0, 300.0, 2560.0, 1400.0), (0.0, 0.0)),
        ] {
            assert_eq!(screen.place_for(window), place, "{window:?}");
        }
    }
}

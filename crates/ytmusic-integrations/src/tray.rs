//! The icon in the system tray and its menu, as in Electron.
//!
//! On Linux it speaks StatusNotifierItem over D-Bus (`ksni`), without GTK.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once, RwLock};

use tokio::sync::mpsc::UnboundedSender;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, TrayIconId,
};
use ytmusic_core::{Track, TrayIconStyle};

use crate::notifications::words;
use crate::types::IntegrationEvent;

const TRAY_ICON_SIZE: u32 = 48;

const APP_NAME: &str = "YTMusic";
const TRAY_ID: &str = "ytmusic-tray";

/// Windows has room for 128 UTF-16 units, and the last one has to stay empty.
const MOST_OF_HINT: usize = 127;
/// What the artists get of it, however long the name of the song is.
const SURE_OF_ARTISTS: usize = 40;
/// Desktops on Linux show the title of the icon above the hint.
const HAS_HEADING: bool = cfg!(all(unix, not(target_os = "macos")));

static TRAY_EVENT_HANDLER_INIT: Once = Once::new();
static ACTIVE_TRAY_DISPATCH: RwLock<Option<TrayDispatch>> = RwLock::new(None);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

struct TrayDispatch {
    generation: u64,
    tray_id: TrayIconId,
    tx: UnboundedSender<IntegrationEvent>,
}

/// Manages the OS system tray icon, context menu, and event forwarding.
pub struct TrayBridge {
    tray: TrayIcon,
    colour: Colour,
    hint: String,
    generation: u64,
}

impl TrayBridge {
    /// Fails where there is no tray, such as in a session without a `StatusNotifierWatcher`.
    pub fn new(
        style: TrayIconStyle,
        is_dark: bool,
        tx: UnboundedSender<IntegrationEvent>,
    ) -> Result<Self, String> {
        check_tray_availability()?;

        let title = MenuItem::new(APP_NAME, false, None);
        let show_hide = MenuItem::new("Show/Hide Window", true, None);
        let play_pause = MenuItem::new("Play/Pause", true, None);
        let previous = MenuItem::new("Previous", true, None);
        let next = MenuItem::new("Next", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &title,
            &PredefinedMenuItem::separator(),
            &show_hide,
            &play_pause,
            &previous,
            &next,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|err| format!("Failed to construct system tray menu: {err}"))?;

        let colour = Colour::of(style, is_dark);
        let icon = build_tray_icon(colour)?;
        let hint = hint("", "", false, HAS_HEADING);

        let builder = TrayIconBuilder::new()
            .with_id(TRAY_ID)
            .with_title(APP_NAME)
            .with_tooltip(&hint)
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .with_menu_on_left_click(cfg!(target_os = "macos"));

        let tray = builder
            .build()
            .map_err(|err| format!("Failed to initialize system tray icon: {err}"))?;
        // If Windows did not take the icon, such as at login, only the next call says so
        tray.set_tooltip(Some(&hint))
            .map_err(|err| format!("The taskbar did not take the icon: {err}"))?;

        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        install_tray_icon_event_router(generation, tray.id().clone(), tx.clone());
        install_menu_event_router(
            tx,
            [
                (show_hide.id().clone(), IntegrationEvent::ToggleMainWindow),
                (play_pause.id().clone(), IntegrationEvent::TogglePlayPause),
                (previous.id().clone(), IntegrationEvent::Previous),
                (next.id().clone(), IntegrationEvent::Next),
                (quit.id().clone(), IntegrationEvent::QuitApp),
            ],
        );

        Ok(Self {
            tray,
            colour,
            hint,
            generation,
        })
    }

    pub fn set_style(&mut self, style: TrayIconStyle, is_dark: bool) {
        let colour = Colour::of(style, is_dark);
        if self.colour == colour {
            return;
        }
        let drawn = build_tray_icon(colour).and_then(|icon| {
            let set = self.tray.set_icon(Some(icon));
            set.map_err(|error| error.to_string())
        });
        match drawn {
            Ok(()) => self.colour = colour,
            Err(error) => tracing::warn!("The tray icon stays as it is: {error}"),
        }
    }

    /// The hidden window that hears of the clicks.
    #[cfg(windows)]
    pub fn window(&self) -> isize {
        self.tray.window_handle() as isize
    }

    /// Says what plays when the pointer is on the icon.
    pub fn update_playback(&mut self, track: Option<&Track>, playing: bool) {
        let (song, by) = track.map(words).unwrap_or_default();
        let hint = hint(&song, &by, playing, HAS_HEADING);
        if self.hint == hint {
            return;
        }
        match self.tray.set_tooltip(Some(&hint)) {
            Ok(()) => self.hint = hint,
            Err(error) => tracing::debug!("The hint of the tray icon stays as it is: {error}"),
        }
    }
}

impl Drop for TrayBridge {
    fn drop(&mut self) {
        let mut active = ACTIVE_TRAY_DISPATCH
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let is_current = active
            .as_ref()
            .is_some_and(|dispatch| dispatch.generation == self.generation);
        if is_current {
            *active = None;
            MenuEvent::set_event_handler(None);
        }
    }
}

fn install_menu_event_router(
    tx: UnboundedSender<IntegrationEvent>,
    actions: [(MenuId, IntegrationEvent); 5],
) {
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let action = actions.iter().find(|(id, _)| *id == event.id);
        if let Some((_, action)) = action {
            let _ = tx.send(action.clone());
        }
    })));
}

fn install_tray_icon_event_router(
    generation: u64,
    tray_id: TrayIconId,
    tx: UnboundedSender<IntegrationEvent>,
) {
    {
        let mut active = ACTIVE_TRAY_DISPATCH
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *active = Some(TrayDispatch {
            generation,
            tray_id,
            tx,
        });
    }

    TRAY_EVENT_HANDLER_INIT.call_once(|| {
        TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
            let TrayIconEvent::Click {
                id,
                button,
                button_state: MouseButtonState::Up,
                ..
            } = event
            else {
                return;
            };

            let action = match button {
                MouseButton::Left if !cfg!(target_os = "macos") => {
                    Some(IntegrationEvent::ShowMainWindow)
                }
                MouseButton::Middle => Some(IntegrationEvent::TogglePlayPause),
                _ => None,
            };

            let Some(action) = action else {
                return;
            };

            let tx = {
                let active = ACTIVE_TRAY_DISPATCH
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                active
                    .as_ref()
                    .filter(|dispatch| dispatch.tray_id == id)
                    .map(|dispatch| dispatch.tx.clone())
            };

            if let Some(tx) = tx {
                let _ = tx.send(action);
            }
        }));
    });
}

fn hint(song: &str, by: &str, playing: bool, has_heading: bool) -> String {
    if song.is_empty() {
        return if has_heading { "" } else { APP_NAME }.to_owned();
    }
    let before = if has_heading { "" } else { "YTMusic: " };
    let between = if by.is_empty() { "" } else { " by " };
    let after = if playing { " (playing)" } else { " (paused)" };

    let room = MOST_OF_HINT - units(before) - units(between) - units(after);
    let song = shorten(song, room - units(by).min(SURE_OF_ARTISTS));
    let by = shorten(by, room - units(&song));
    format!("{before}{song}{between}{by}{after}")
}

/// How long Windows takes a text to be.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn shorten(text: &str, most: usize) -> String {
    if units(text) <= most {
        return text.to_owned();
    }
    let mut length = units("…");
    let fits = |letter: &char| {
        length += letter.len_utf16();
        length <= most
    };
    let start: String = text.chars().take_while(fits).collect();
    format!("{}…", start.trim_end_matches([' ', ',']))
}

/// The disc of the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Colour {
    White,
    Black,
}

impl Colour {
    /// Left to the app it stands out from the panel, which is as dark as the system is.
    const fn of(style: TrayIconStyle, is_dark: bool) -> Self {
        match style {
            TrayIconStyle::White => Self::White,
            TrayIconStyle::Black => Self::Black,
            TrayIconStyle::Auto if is_dark => Self::White,
            TrayIconStyle::Auto => Self::Black,
        }
    }

    /// The grey of the disc at its upper left and its lower right end, and that of the sign on it.
    const fn greys(self) -> (f32, f32, f32) {
        match self {
            Self::White => (190.0, 255.0, 0.0),
            Self::Black => (78.0, 0.0, 255.0),
        }
    }
}

/// A disc with a play sign on it, with 4 by 4 samples for every pixel.
fn draw_tray_icon(colour: Colour) -> Vec<u8> {
    const SAMPLES: u32 = 4;
    const CENTER: f32 = 0.5;
    const RADIUS: f32 = 0.46;
    const SIGN: [(f32, f32); 3] = [(0.38, 0.29), (0.38, 0.71), (0.71, 0.5)];

    let (from, to, sign) = colour.greys();
    let mut rgba = Vec::with_capacity((TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize);
    for y in 0..TRAY_ICON_SIZE {
        for x in 0..TRAY_ICON_SIZE {
            let (mut grey, mut covered) = (0.0, 0.0);
            for sample in 0..SAMPLES * SAMPLES {
                let at = |pixel: u32, step: u32| {
                    let step = (step as f32 + 0.5) / SAMPLES as f32;
                    (pixel as f32 + step) / TRAY_ICON_SIZE as f32
                };
                let point = (at(x, sample % SAMPLES), at(y, sample / SAMPLES));
                if (point.0 - CENTER).hypot(point.1 - CENTER) > RADIUS {
                    continue;
                }
                let along = (point.0 + point.1) / 2.0;
                let along = ((along - CENTER) / (RADIUS * 1.4) + 0.5).clamp(0.0, 1.0);
                covered += 1.0;
                grey += if point_in_triangle(point, SIGN[0], SIGN[1], SIGN[2]) {
                    sign
                } else {
                    from + (to - from) * along
                };
            }
            let grey = if covered > 0.0 { grey / covered } else { 0.0 };
            let alpha = covered / (SAMPLES * SAMPLES) as f32 * 255.0;
            let grey = grey.round() as u8;
            rgba.extend_from_slice(&[grey, grey, grey, alpha.round() as u8]);
        }
    }
    rgba
}

fn build_tray_icon(colour: Colour) -> Result<Icon, String> {
    let size = TRAY_ICON_SIZE;
    Icon::from_rgba_with_scale(draw_tray_icon(colour), size, size, 2.0)
        .map_err(|error| format!("Failed to create tray icon image: {error}"))
}

fn point_in_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let sign = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| -> f32 {
        (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
    };
    let d1 = sign(p, a, b);
    let d2 = sign(p, b, c);
    let d3 = sign(p, c, a);

    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn check_tray_availability() -> Result<(), String> {
    let display = std::env::var("DISPLAY").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let dbus_addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime_bus_exists = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .map(|dir| std::path::Path::new(&dir).join("bus").exists())
        .unwrap_or(false);

    validate_linux_tray_env(
        display.as_deref(),
        wayland_display.as_deref(),
        dbus_addr.as_deref(),
        runtime_bus_exists,
    )?;

    if let Some(has_watcher) = probe_status_notifier_watcher()
        && !has_watcher
    {
        return Err(
            "System tray unavailable: org.kde.StatusNotifierWatcher is not running in this session"
                .to_string(),
        );
    }

    Ok(())
}

/// A menu that is made on any other thread ends this one, with everything else on it.
#[cfg(target_os = "macos")]
fn check_tray_availability() -> Result<(), String> {
    objc2::MainThreadMarker::new()
        .map(|_| ())
        .ok_or_else(|| "macOS only takes one from the main thread".to_owned())
}

#[cfg(windows)]
fn check_tray_availability() -> Result<(), String> {
    Ok(())
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn validate_linux_tray_env(
    display: Option<&str>,
    wayland_display: Option<&str>,
    dbus_addr: Option<&str>,
    runtime_bus_exists: bool,
) -> Result<(), String> {
    let has_display = display.is_some_and(|v| !v.trim().is_empty())
        || wayland_display.is_some_and(|v| !v.trim().is_empty());
    if !has_display {
        return Err(
            "System tray unavailable in headless session (no DISPLAY or WAYLAND_DISPLAY)"
                .to_string(),
        );
    }

    let has_dbus = dbus_addr.is_some_and(|v| !v.trim().is_empty()) || runtime_bus_exists;
    if !has_dbus {
        return Err(
            "System tray unavailable: no D-Bus session bus detected for StatusNotifierItem"
                .to_string(),
        );
    }

    Ok(())
}

/// Best-effort D-Bus check for `org.kde.StatusNotifierWatcher` ownership on Linux/BSD.
///
/// Returns `Some(true)` if a watcher owns the well-known name, `Some(false)` if D-Bus explicitly
/// reports no owner (for example, Wayland desktops without an SNI tray host), or `None` if no
/// D-Bus CLI helper is installed so the caller can fall back directly to `tray-icon`.
#[cfg(all(unix, not(target_os = "macos")))]
fn probe_status_notifier_watcher() -> Option<bool> {
    use std::process::Command;

    if let Ok(output) = Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            "org.kde.StatusNotifierWatcher",
        ])
        .output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains("true") {
            return Some(true);
        }
        if stdout.contains("false") {
            return Some(false);
        }
    }

    if let Ok(output) = Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply=literal",
            "--dest=org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus.NameHasOwner",
            "string:org.kde.StatusNotifierWatcher",
        ])
        .output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains("boolean true") {
            return Some(true);
        }
        if stdout.contains("boolean false") {
            return Some(false);
        }
    }

    if let Ok(output) = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.DBus",
            "--object-path",
            "/org/freedesktop/DBus",
            "--method",
            "org.freedesktop.DBus.NameHasOwner",
            "org.kde.StatusNotifierWatcher",
        ])
        .output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains("true") {
            return Some(true);
        }
        if stdout.contains("false") {
            return Some(false);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_stands_out_from_the_panel() {
        let of = Colour::of;
        assert_eq!(of(TrayIconStyle::Auto, true), Colour::White);
        assert_eq!(of(TrayIconStyle::Auto, false), Colour::Black);
        assert_eq!(of(TrayIconStyle::White, false), Colour::White);
        assert_eq!(of(TrayIconStyle::Black, true), Colour::Black);

        for (colour, sign, rim) in [(Colour::White, 0, 150..=255), (Colour::Black, 255, 0..=90)] {
            let rgba = draw_tray_icon(colour);
            let at = |x: u32, y: u32| {
                let place = ((y * TRAY_ICON_SIZE + x) * 4) as usize;
                [rgba[place], rgba[place + 3]]
            };
            let middle = TRAY_ICON_SIZE / 2;
            assert_eq!(at(middle, middle), [sign, 255]);
            assert_eq!(at(0, 0)[1], 0);
            let [grey, alpha] = at(middle, 5);
            assert!(rim.contains(&grey) && alpha == 255);
            assert!(build_tray_icon(colour).is_ok());
        }
    }

    #[test]
    fn linux_tray_env_validation_rejects_headless_and_missing_dbus() {
        assert!(validate_linux_tray_env(None, None, Some("unix:path=/tmp/bus"), true).is_err());
        assert!(
            validate_linux_tray_env(Some(""), Some("  "), Some("unix:path=/tmp/bus"), true)
                .is_err()
        );
        assert!(validate_linux_tray_env(Some(":0"), None, None, false).is_err());
        assert!(validate_linux_tray_env(None, Some("wayland-0"), None, true).is_ok());
        assert!(
            validate_linux_tray_env(Some(":0"), None, Some("unix:path=/tmp/bus"), false).is_ok()
        );
    }

    #[test]
    fn the_hint_says_the_song_and_who_it_is_by() {
        let under_heading = |song, by, playing| hint(song, by, playing, true);
        let alone = |song, by, playing| hint(song, by, playing, false);

        assert_eq!(under_heading("", "", true), "");
        assert_eq!(alone("", "M83", false), "YTMusic");
        assert_eq!(
            under_heading("Midnight City", "M83", true),
            "Midnight City by M83 (playing)"
        );
        assert_eq!(
            alone("Midnight City", "M83", false),
            "YTMusic: Midnight City by M83 (paused)"
        );
        assert_eq!(
            alone("Midnight City", "", true),
            "YTMusic: Midnight City (playing)"
        );
    }

    #[test]
    fn a_long_hint_keeps_the_artist_and_fits_on_windows() {
        let song = "Violin Concerto in D Major, Op. 35, TH 59: I. Allegro moderato - \
                    Moderato assai (Live at the Philharmonie)";
        let by = "Pyotr Ilyich Tchaikovsky, Janine Jansen, Mahler Chamber Orchestra";
        assert_eq!(
            hint(song, by, true, false),
            "YTMusic: Violin Concerto in D Major, Op. 35, TH 59: I. Allegro moderato… \
             by Pyotr Ilyich Tchaikovsky, Janine Jansen… (playing)"
        );
        assert_eq!(
            hint("Short", by, true, false),
            format!("YTMusic: Short by {by} (playing)")
        );
        assert_eq!(
            hint(song, "M83", true, true),
            format!("{song} by M83 (playing)")
        );

        let notes = "🎵".repeat(90);
        let hint = hint(&notes, &notes, true, false);
        assert!(hint.contains("🎵… by 🎵") && hint.ends_with("🎵… (playing)"));
        assert!(hint.encode_utf16().count() <= 127, "{hint}");
    }
}

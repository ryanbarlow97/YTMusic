//! Cross-platform system tray integration backed by `tray-icon` 0.29.
//!
//! On Linux/BSD this uses the pure-Rust D-Bus StatusNotifierItem (`ksni`) backend with no GTK
//! dependency. On Windows and macOS it uses native Win32 and AppKit status-bar APIs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once, RwLock};

use tokio::sync::mpsc::UnboundedSender;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, TrayIconId,
};
use ytmusic_core::TrayIconStyle;

use crate::types::IntegrationEvent;

/// Width and height in pixels of the programmatically generated tray icon.
pub const TRAY_ICON_SIZE: u32 = 32;

const APP_NAME: &str = "YTMusic";
const TRAY_ID: &str = "ytmusic-tray";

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
    play_pause_item: MenuItem,
    style: TrayIconStyle,
    generation: u64,
}

impl TrayBridge {
    /// Creates the system tray icon and attaches its context menu and click handlers.
    ///
    /// Returns `Err` cleanly in headless environments or Linux/Wayland sessions without a
    /// `StatusNotifierWatcher` service instead of panicking.
    pub fn new(
        style: TrayIconStyle,
        tx: UnboundedSender<IntegrationEvent>,
    ) -> Result<Self, String> {
        check_tray_availability()?;

        let show_hide_item = MenuItem::new("Show/Hide Main Window", true, None);
        let miniplayer_item = MenuItem::new("Toggle Miniplayer", true, None);
        let play_pause_item = MenuItem::new("Play", true, None);
        let previous_item = MenuItem::new("Previous", true, None);
        let next_item = MenuItem::new("Next", true, None);
        let separator = PredefinedMenuItem::separator();
        let quit_item = MenuItem::new("Quit", true, None);

        let show_hide_id = show_hide_item.id().clone();
        let miniplayer_id = miniplayer_item.id().clone();
        let play_pause_id = play_pause_item.id().clone();
        let previous_id = previous_item.id().clone();
        let next_id = next_item.id().clone();
        let quit_id = quit_item.id().clone();

        let menu = Menu::new();
        menu.append_items(&[
            &show_hide_item,
            &miniplayer_item,
            &play_pause_item,
            &previous_item,
            &next_item,
            &separator,
            &quit_item,
        ])
        .map_err(|err| format!("Failed to construct system tray menu: {err}"))?;

        let icon = build_tray_icon(style)?;

        let builder = TrayIconBuilder::new()
            .with_id(TRAY_ID)
            .with_title(APP_NAME)
            .with_tooltip(APP_NAME)
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .with_menu_on_left_click(cfg!(target_os = "macos"));

        let tray = builder
            .build()
            .map_err(|err| format!("Failed to initialize system tray icon: {err}"))?;

        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        install_tray_icon_event_router(generation, tray.id().clone(), tx.clone());
        install_menu_event_router(
            tx,
            MenuActionIds {
                show_hide: show_hide_id,
                miniplayer: miniplayer_id,
                play_pause: play_pause_id,
                previous: previous_id,
                next: next_id,
                quit: quit_id,
            },
        );

        Ok(Self {
            tray,
            play_pause_item,
            style,
            generation,
        })
    }

    /// Switches the tray icon style live without recreating the tray item.
    pub fn set_style(&mut self, style: TrayIconStyle) {
        if self.style == style {
            return;
        }
        match build_tray_icon(style) {
            Ok(icon) => match self.tray.set_icon(Some(icon)) {
                Ok(()) => self.style = style,
                Err(err) => {
                    tracing::warn!(%err, ?style, "Failed to update system tray icon");
                }
            },
            Err(err) => {
                tracing::warn!(%err, ?style, "Failed to render system tray icon");
            }
        }
    }

    /// Updates the tray tooltip and Play/Pause menu item label to reflect playback state.
    pub fn update_playback(&mut self, title: Option<&str>, playing: bool) {
        let play_pause_label = if playing { "Pause" } else { "Play" };
        self.play_pause_item.set_text(play_pause_label);

        let tooltip = format_tray_tooltip(title, playing);
        if let Err(err) = self.tray.set_tooltip(Some(&tooltip)) {
            tracing::debug!(%err, "Failed to update system tray tooltip");
        }
    }

    /// Returns the currently active tray icon style.
    pub fn style(&self) -> TrayIconStyle {
        self.style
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

struct MenuActionIds {
    show_hide: MenuId,
    miniplayer: MenuId,
    play_pause: MenuId,
    previous: MenuId,
    next: MenuId,
    quit: MenuId,
}

fn install_menu_event_router(tx: UnboundedSender<IntegrationEvent>, ids: MenuActionIds) {
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let mapped = if event.id == ids.show_hide {
            Some(IntegrationEvent::ToggleMainWindow)
        } else if event.id == ids.miniplayer {
            Some(IntegrationEvent::ToggleMiniplayer)
        } else if event.id == ids.play_pause {
            Some(IntegrationEvent::TogglePlayPause)
        } else if event.id == ids.previous {
            Some(IntegrationEvent::Previous)
        } else if event.id == ids.next {
            Some(IntegrationEvent::Next)
        } else if event.id == ids.quit {
            Some(IntegrationEvent::QuitApp)
        } else {
            None
        };

        if let Some(integration_event) = mapped {
            let _ = tx.send(integration_event);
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

fn format_tray_tooltip(title: Option<&str>, playing: bool) -> String {
    const MAX_TITLE_CHARS: usize = 80;
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(track_title) => {
            let state = if playing { "Playing" } else { "Paused" };
            let display_title = if track_title.chars().count() > MAX_TITLE_CHARS {
                let truncated: String = track_title.chars().take(MAX_TITLE_CHARS - 1).collect();
                format!("{truncated}…")
            } else {
                track_title.to_string()
            };
            format!("{APP_NAME} — {display_title} ({state})")
        }
        None => APP_NAME.to_string(),
    }
}

/// Generates a crisp anti-aliased 32x32 RGBA tray icon in memory for the requested style.
///
/// The icon depicts a circular musical disc with a centered play triangle using 4x4 subpixel
/// supersampling and straight-alpha blending so no external icon asset file is required.
pub fn generate_tray_icon_rgba(style: TrayIconStyle) -> (Vec<u8>, u32, u32) {
    const SIZE: u32 = TRAY_ICON_SIZE;
    const SUBSAMPLES: u32 = 4;
    const INV_SUBSAMPLES: f32 = 1.0 / SUBSAMPLES as f32;
    const TOTAL_SAMPLES: f32 = (SUBSAMPLES * SUBSAMPLES) as f32;

    const CENTER: f32 = SIZE as f32 * 0.5;
    const OUTER_RADIUS: f32 = 14.5;
    const GROOVE_INNER: f32 = 10.6;
    const GROOVE_OUTER: f32 = 11.4;

    // Optically centered play triangle inside the 32x32 disc.
    const TRI_TOP: (f32, f32) = (12.6, 10.0);
    const TRI_BOTTOM: (f32, f32) = (12.6, 22.0);
    const TRI_TIP: (f32, f32) = (22.8, 16.0);

    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);

    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut sum_r = 0.0_f32;
            let mut sum_g = 0.0_f32;
            let mut sum_b = 0.0_f32;
            let mut sum_a = 0.0_f32;

            for sy in 0..SUBSAMPLES {
                let py = y as f32 + (sy as f32 + 0.5) * INV_SUBSAMPLES;
                for sx in 0..SUBSAMPLES {
                    let px = x as f32 + (sx as f32 + 0.5) * INV_SUBSAMPLES;

                    let dx = px - CENTER;
                    let dy = py - CENTER;
                    let dist = (dx * dx + dy * dy).sqrt();

                    if dist > OUTER_RADIUS {
                        continue;
                    }

                    let in_play = point_in_triangle((px, py), TRI_TOP, TRI_BOTTOM, TRI_TIP);

                    let sample = match style {
                        TrayIconStyle::Auto => {
                            if in_play {
                                Some((255.0_f32, 255.0_f32, 255.0_f32, 1.0_f32))
                            } else {
                                // Smooth coral-red disc gradient with a subtle concentric vinyl ring.
                                let t = ((py - (CENTER - OUTER_RADIUS)) / (2.0 * OUTER_RADIUS))
                                    .clamp(0.0, 1.0);
                                let mut r = 255.0 - 33.0 * t;
                                let mut g = 74.0 - 40.0 * t;
                                let mut b = 92.0 - 36.0 * t;

                                if (GROOVE_INNER..=GROOVE_OUTER).contains(&dist) {
                                    r *= 0.86;
                                    g *= 0.84;
                                    b *= 0.86;
                                }

                                Some((r, g, b, 1.0))
                            }
                        }
                        TrayIconStyle::White => {
                            if in_play {
                                None
                            } else {
                                Some((255.0, 255.0, 255.0, 1.0))
                            }
                        }
                        TrayIconStyle::Black => {
                            if in_play {
                                None
                            } else {
                                Some((0.0, 0.0, 0.0, 1.0))
                            }
                        }
                    };

                    if let Some((r, g, b, a)) = sample {
                        sum_r += r * a;
                        sum_g += g * a;
                        sum_b += b * a;
                        sum_a += a;
                    }
                }
            }

            if sum_a > 0.0 {
                let out_r = (sum_r / sum_a).round().clamp(0.0, 255.0) as u8;
                let out_g = (sum_g / sum_a).round().clamp(0.0, 255.0) as u8;
                let out_b = (sum_b / sum_a).round().clamp(0.0, 255.0) as u8;
                let out_a = ((sum_a / TOTAL_SAMPLES) * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba.extend_from_slice(&[out_r, out_g, out_b, out_a]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    (rgba, SIZE, SIZE)
}

fn build_tray_icon(style: TrayIconStyle) -> Result<Icon, String> {
    let (rgba, width, height) = generate_tray_icon_rgba(style);
    Icon::from_rgba_with_scale(rgba, width, height, 2.0)
        .map_err(|err| format!("Failed to create tray icon image: {err}"))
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

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn check_tray_availability() -> Result<(), String> {
    Ok(())
}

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
    fn tray_icons_have_expected_rgba_dimensions_and_non_empty_pixels() {
        for style in [
            TrayIconStyle::Auto,
            TrayIconStyle::White,
            TrayIconStyle::Black,
        ] {
            let (rgba, width, height) = generate_tray_icon_rgba(style);
            assert_eq!(width, TRAY_ICON_SIZE);
            assert_eq!(height, TRAY_ICON_SIZE);
            assert_eq!(rgba.len(), (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize);

            let opaque_pixels = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] > 0)
                .count();
            let transparent_pixels = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] == 0)
                .count();
            assert!(
                opaque_pixels > 200,
                "style {style:?} should have substantial visible pixels, got {opaque_pixels}"
            );
            assert!(
                transparent_pixels > 50,
                "style {style:?} should keep transparent outer corners, got {transparent_pixels}"
            );

            // Top-left corner (0, 0) lies outside the circle and must be transparent.
            assert_eq!(&rgba[0..4], &[0, 0, 0, 0]);

            // Icon constructor validates dimensions and pixel alignment.
            assert!(build_tray_icon(style).is_ok());
        }
    }

    #[test]
    fn tray_icon_styles_produce_distinct_color_palettes() {
        let (auto_rgba, _, _) = generate_tray_icon_rgba(TrayIconStyle::Auto);
        let (white_rgba, _, _) = generate_tray_icon_rgba(TrayIconStyle::White);
        let (black_rgba, _, _) = generate_tray_icon_rgba(TrayIconStyle::Black);

        assert_ne!(auto_rgba, white_rgba);
        assert_ne!(auto_rgba, black_rgba);
        assert_ne!(white_rgba, black_rgba);

        // Center pixel (16, 16) sits inside the play triangle:
        // Auto renders a white play symbol; White/Black knock it out transparently.
        let center_offset = ((16 * TRAY_ICON_SIZE + 16) * 4) as usize;
        assert_eq!(
            &auto_rgba[center_offset..center_offset + 4],
            &[255, 255, 255, 255]
        );
        assert_eq!(white_rgba[center_offset + 3], 0);
        assert_eq!(black_rgba[center_offset + 3], 0);

        // Disc body pixel (16, 6) lies inside the upper disc outside the triangle:
        let disc_offset = ((6 * TRAY_ICON_SIZE + 16) * 4) as usize;
        let auto_px = &auto_rgba[disc_offset..disc_offset + 4];
        assert!(auto_px[0] > 200 && auto_px[0] > auto_px[1] && auto_px[3] == 255);
        assert_eq!(
            &white_rgba[disc_offset..disc_offset + 4],
            &[255, 255, 255, 255]
        );
        assert_eq!(&black_rgba[disc_offset..disc_offset + 4], &[0, 0, 0, 255]);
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
    fn tooltip_formatting_reflects_track_and_state() {
        assert_eq!(format_tray_tooltip(None, false), "YTMusic");
        assert_eq!(format_tray_tooltip(Some("   "), true), "YTMusic");
        assert_eq!(
            format_tray_tooltip(Some("Midnight City"), true),
            "YTMusic — Midnight City (Playing)"
        );
        assert_eq!(
            format_tray_tooltip(Some("Midnight City"), false),
            "YTMusic — Midnight City (Paused)"
        );
    }
}

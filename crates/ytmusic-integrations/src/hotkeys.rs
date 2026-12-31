//! Cross-platform global hotkey integration backed by `global-hotkey` 0.11.
//!
//! Supports Windows, macOS, and Linux/BSD under X11. On Wayland sessions where X11 global key
//! grabs are unavailable, initialization returns a descriptive `Err` without panicking.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once, RwLock};

use global_hotkey::hotkey::{CMD_OR_CTRL, Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tokio::sync::mpsc::UnboundedSender;
use ytmusic_core::HotkeysSettings;

use crate::types::IntegrationEvent;

const VOLUME_STEP: f32 = 0.05;

static HOTKEY_HANDLER_INIT: Once = Once::new();
static ACTIVE_DISPATCH: RwLock<Option<HotkeyDispatch>> = RwLock::new(None);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

struct HotkeyDispatch {
    generation: u64,
    tx: UnboundedSender<IntegrationEvent>,
    bindings: Arc<RwLock<HashMap<u32, IntegrationEvent>>>,
}

/// Manages OS-level global keyboard shortcuts and forwards press events to the application loop.
pub struct HotkeyBridge {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    bindings: Arc<RwLock<HashMap<u32, IntegrationEvent>>>,
    generation: u64,
}

impl HotkeyBridge {
    /// Initializes the OS global hotkey manager and routes hotkey press events to `tx`.
    ///
    /// Returns `Err` cleanly on Wayland sessions or headless Linux sessions where X11 global grabs
    /// are unsupported.
    pub fn new(tx: UnboundedSender<IntegrationEvent>) -> Result<Self, String> {
        check_hotkey_availability()?;

        let manager = GlobalHotKeyManager::new()
            .map_err(|err| format!("Failed to initialize global hotkey manager: {err}"))?;

        let bindings = Arc::new(RwLock::new(HashMap::new()));
        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        install_hotkey_event_router(generation, tx, Arc::clone(&bindings));

        Ok(Self {
            manager,
            registered: Vec::new(),
            bindings,
            generation,
        })
    }

    /// Synchronizes registered global hotkeys with `settings`.
    ///
    /// Unregisters all previously registered bindings, then registers every non-empty binding in
    /// `settings`. Returns non-fatal diagnostic strings for any invalid, duplicate, or conflicting
    /// shortcuts while keeping all remaining valid shortcuts active.
    pub fn sync(&mut self, settings: &HotkeysSettings) -> Vec<String> {
        {
            let mut map = self
                .bindings
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.clear();
        }

        for old_hotkey in self.registered.drain(..) {
            if let Err(err) = self.manager.unregister(old_hotkey) {
                tracing::debug!(%err, hotkey = %old_hotkey, "Failed to unregister previous hotkey");
            }
        }

        let desired: [(&str, Option<&str>, IntegrationEvent); 10] = [
            (
                "Play/Pause",
                settings.play_pause.as_deref(),
                IntegrationEvent::TogglePlayPause,
            ),
            ("Next", settings.next.as_deref(), IntegrationEvent::Next),
            (
                "Previous",
                settings.previous.as_deref(),
                IntegrationEvent::Previous,
            ),
            (
                "Volume Up",
                settings.volume_up.as_deref(),
                IntegrationEvent::VolumeDelta(VOLUME_STEP),
            ),
            (
                "Volume Down",
                settings.volume_down.as_deref(),
                IntegrationEvent::VolumeDelta(-VOLUME_STEP),
            ),
            (
                "Mute",
                settings.mute.as_deref(),
                IntegrationEvent::ToggleMute,
            ),
            (
                "Like",
                settings.like.as_deref(),
                IntegrationEvent::ToggleLike,
            ),
            (
                "Dislike",
                settings.dislike.as_deref(),
                IntegrationEvent::ToggleDislike,
            ),
            (
                "Shuffle",
                settings.shuffle.as_deref(),
                IntegrationEvent::ToggleShuffle,
            ),
            (
                "Repeat",
                settings.repeat.as_deref(),
                IntegrationEvent::CycleRepeat,
            ),
        ];

        let mut errors = Vec::new();
        let mut active_bindings = HashMap::new();

        for (label, raw_spec, event) in desired {
            let Some(spec) = raw_spec.map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };

            let hotkey = match parse_shortcut(spec) {
                Ok(hk) => hk,
                Err(err) => {
                    errors.push(format!("{label}: {err}"));
                    continue;
                }
            };

            if active_bindings.contains_key(&hotkey.id()) {
                errors.push(format!(
                    "{label}: shortcut '{spec}' duplicates another configured binding"
                ));
                continue;
            }

            match self.manager.register(hotkey) {
                Ok(()) => {
                    self.registered.push(hotkey);
                    active_bindings.insert(hotkey.id(), event);
                }
                Err(global_hotkey::Error::AlreadyRegistered(_)) => {
                    errors.push(format!(
                        "{label}: shortcut '{spec}' is already in use by another application"
                    ));
                }
                Err(err) => {
                    errors.push(format!(
                        "{label}: unable to register shortcut '{spec}': {err}"
                    ));
                }
            }
        }

        let mut map = self
            .bindings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map = active_bindings;

        errors
    }

    /// Returns the number of currently active global hotkey registrations.
    pub fn registered_count(&self) -> usize {
        self.registered.len()
    }
}

impl Drop for HotkeyBridge {
    fn drop(&mut self) {
        for hotkey in self.registered.drain(..) {
            let _ = self.manager.unregister(hotkey);
        }

        let mut active = ACTIVE_DISPATCH
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let is_current = active
            .as_ref()
            .is_some_and(|dispatch| dispatch.generation == self.generation);
        if is_current {
            *active = None;
        }
    }
}

/// Parses a human-readable shortcut specification such as `"Ctrl+Alt+P"`, `"Super+Shift+Right"`,
/// `"MediaPlayPause"`, or `"Ctrl+Shift+Up"` into a [`HotKey`].
pub fn parse_shortcut(spec: &str) -> Result<HotKey, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err("Shortcut cannot be empty".to_string());
    }

    let mut mods = Modifiers::empty();
    let mut main_key: Option<Code> = None;

    for raw_token in trimmed.split('+') {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(format!("Invalid shortcut '{spec}': empty key segment"));
        }

        if main_key.is_some() {
            return Err(format!(
                "Invalid shortcut '{spec}': modifiers must precede a single main key"
            ));
        }

        if let Some(modifier) = parse_modifier_token(token) {
            mods |= modifier;
            continue;
        }

        main_key = Some(parse_key_token(token, spec)?);
    }

    let key = main_key
        .ok_or_else(|| format!("Invalid shortcut '{spec}': expected a main key after modifiers"))?;

    let mods_opt = if mods.is_empty() { None } else { Some(mods) };
    Ok(HotKey::new(mods_opt, key))
}

/// Formats a [`HotKey`] back into a clean human-readable shortcut string that roundtrips through
/// [`parse_shortcut`].
pub fn format_shortcut(hotkey: &HotKey) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if hotkey.mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl".to_string());
    }
    if hotkey.mods.contains(Modifiers::ALT) {
        parts.push("Alt".to_string());
    }
    if hotkey.mods.contains(Modifiers::SHIFT) {
        parts.push("Shift".to_string());
    }
    #[allow(deprecated)]
    if hotkey.mods.intersects(Modifiers::META | Modifiers::SUPER) {
        parts.push("Super".to_string());
    }
    parts.push(format_key_code(hotkey.key));
    parts.join("+")
}

fn parse_modifier_token(token: &str) -> Option<Modifiers> {
    match token.to_ascii_uppercase().as_str() {
        "CTRL" | "CONTROL" => Some(Modifiers::CONTROL),
        "ALT" | "OPTION" | "OPT" => Some(Modifiers::ALT),
        "SHIFT" => Some(Modifiers::SHIFT),
        "SUPER" | "META" | "CMD" | "COMMAND" | "WIN" | "WINDOWS" => Some(Modifiers::META),
        "CMDORCTRL" | "COMMANDORCTRL" | "CMDORCONTROL" | "COMMANDORCONTROL" => Some(CMD_OR_CTRL),
        _ => None,
    }
}

fn parse_key_token(token: &str, full_spec: &str) -> Result<Code, String> {
    let normalized = token.to_ascii_uppercase().replace(['_', '-'], "");
    let code = match normalized.as_str() {
        "RETURN" => Some(Code::Enter),
        "DEL" => Some(Code::Delete),
        "INS" => Some(Code::Insert),
        "PGUP" => Some(Code::PageUp),
        "PGDN" | "PGDOWN" => Some(Code::PageDown),
        "SPACEBAR" => Some(Code::Space),
        "BKSP" => Some(Code::Backspace),
        "PLUS" => Some(Code::Equal),
        "PLAYPAUSE" => Some(Code::MediaPlayPause),
        "MEDIANEXT" | "MEDIANEXTTRACK" | "NEXTTRACK" => Some(Code::MediaTrackNext),
        "MEDIAPREV" | "MEDIAPREVIOUS" | "MEDIAPREVIOUSTRACK" | "PREVTRACK" | "PREVIOUSTRACK" => {
            Some(Code::MediaTrackPrevious)
        }
        "MUTE" => Some(Code::AudioVolumeMute),
        "VOLUP" => Some(Code::AudioVolumeUp),
        "VOLDOWN" => Some(Code::AudioVolumeDown),
        "UNIDENTIFIED" => {
            return Err(format!(
                "Invalid shortcut '{full_spec}': unrecognized key '{token}'"
            ));
        }
        _ => None,
    };

    if let Some(code) = code {
        return Ok(code);
    }

    let parsed = HotKey::from_str(&normalized)
        .or_else(|_| HotKey::from_str(token))
        .map_err(|_| format!("Invalid shortcut '{full_spec}': unrecognized key '{token}'"))?;

    if parsed.key == Code::Unidentified {
        return Err(format!(
            "Invalid shortcut '{full_spec}': unrecognized key '{token}'"
        ));
    }

    Ok(parsed.key)
}

fn format_key_code(code: Code) -> String {
    match code {
        Code::ArrowUp => "Up".to_string(),
        Code::ArrowDown => "Down".to_string(),
        Code::ArrowLeft => "Left".to_string(),
        Code::ArrowRight => "Right".to_string(),
        other => {
            let name = other.to_string();
            if let Some(letter) = name.strip_prefix("Key")
                && letter.len() == 1
            {
                letter.to_string()
            } else if let Some(digit) = name.strip_prefix("Digit")
                && digit.len() == 1
            {
                digit.to_string()
            } else {
                name
            }
        }
    }
}

fn install_hotkey_event_router(
    generation: u64,
    tx: UnboundedSender<IntegrationEvent>,
    bindings: Arc<RwLock<HashMap<u32, IntegrationEvent>>>,
) {
    {
        let mut active = ACTIVE_DISPATCH
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *active = Some(HotkeyDispatch {
            generation,
            tx,
            bindings,
        });
    }

    HOTKEY_HANDLER_INIT.call_once(|| {
        GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
            if event.state != HotKeyState::Pressed {
                return;
            }

            let dispatch = {
                let active = ACTIVE_DISPATCH
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                active.as_ref().and_then(|state| {
                    let bindings = state
                        .bindings
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    bindings
                        .get(&event.id)
                        .cloned()
                        .map(|integration_event| (state.tx.clone(), integration_event))
                })
            };

            if let Some((tx, integration_event)) = dispatch {
                let _ = tx.send(integration_event);
            }
        }));
    });
}

#[cfg(all(unix, not(target_os = "macos")))]
fn check_hotkey_availability() -> Result<(), String> {
    let session_type = std::env::var("XDG_SESSION_TYPE").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let display = std::env::var("DISPLAY").ok();

    validate_linux_hotkey_env(
        session_type.as_deref(),
        wayland_display.as_deref(),
        display.as_deref(),
    )
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn check_hotkey_availability() -> Result<(), String> {
    Ok(())
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn validate_linux_hotkey_env(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> Result<(), String> {
    if session_type.is_some_and(|v| v.trim().eq_ignore_ascii_case("wayland"))
        || wayland_display.is_some_and(|v| !v.trim().is_empty())
    {
        return Err(
            "Global hotkeys are unavailable on Wayland sessions (X11 global key grabs are not supported)"
                .to_string(),
        );
    }

    if !x11_display.is_some_and(|v| !v.trim().is_empty()) {
        return Err(
            "Global hotkeys require an active X11 display (DISPLAY is not set)".to_string(),
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_human_shortcuts_and_roundtrips() {
        let cases = [
            (
                "Ctrl+Alt+P",
                HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyP),
                "Ctrl+Alt+P",
            ),
            (
                "Super+Shift+Right",
                HotKey::new(Some(Modifiers::META | Modifiers::SHIFT), Code::ArrowRight),
                "Shift+Super+Right",
            ),
            (
                "MediaPlayPause",
                HotKey::new(None, Code::MediaPlayPause),
                "MediaPlayPause",
            ),
            (
                "Ctrl+Shift+Up",
                HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::ArrowUp),
                "Ctrl+Shift+Up",
            ),
            (
                "  ctrl + alt + f12 ",
                HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::F12),
                "Ctrl+Alt+F12",
            ),
            (
                "Win+Option+Digit5",
                HotKey::new(Some(Modifiers::META | Modifiers::ALT), Code::Digit5),
                "Alt+Super+5",
            ),
            (
                "MediaNext",
                HotKey::new(None, Code::MediaTrackNext),
                "MediaTrackNext",
            ),
            (
                "MediaPrev",
                HotKey::new(None, Code::MediaTrackPrevious),
                "MediaTrackPrevious",
            ),
            (
                "Ctrl+-",
                HotKey::new(Some(Modifiers::CONTROL), Code::Minus),
                "Ctrl+Minus",
            ),
            (
                "Ctrl+=",
                HotKey::new(Some(Modifiers::CONTROL), Code::Equal),
                "Ctrl+Equal",
            ),
            (
                "Ctrl+Space",
                HotKey::new(Some(Modifiers::CONTROL), Code::Space),
                "Ctrl+Space",
            ),
        ];

        for (spec, expected, expected_formatted) in cases {
            let parsed = parse_shortcut(spec).unwrap_or_else(|e| panic!("failed on '{spec}': {e}"));
            assert_eq!(parsed, expected, "mismatch for '{spec}'");

            // Roundtrip via both our human formatter and global-hotkey's Display representation.
            let formatted = format_shortcut(&parsed);
            assert_eq!(formatted, expected_formatted);
            assert_eq!(parse_shortcut(&formatted).unwrap(), parsed);
            assert_eq!(parse_shortcut(&parsed.to_string()).unwrap(), parsed);
        }
    }

    #[test]
    fn rejects_invalid_shortcuts() {
        let invalid = [
            "",
            "   ",
            "Ctrl",
            "Ctrl+Alt",
            "Super+Shift",
            "Ctrl+",
            "+P",
            "Ctrl++P",
            "P+Ctrl",
            "Ctrl+A+B",
            "Ctrl+NotARealKey",
            "Unidentified",
        ];

        for spec in invalid {
            assert!(
                parse_shortcut(spec).is_err(),
                "expected '{spec}' to be rejected"
            );
        }
    }

    #[test]
    fn linux_hotkey_env_validation_rejects_wayland_and_headless() {
        assert!(validate_linux_hotkey_env(Some("wayland"), Some("wayland-0"), Some(":0")).is_err());
        assert!(validate_linux_hotkey_env(Some("Wayland"), None, Some(":0")).is_err());
        assert!(validate_linux_hotkey_env(None, Some("wayland-1"), Some(":0")).is_err());
        assert!(validate_linux_hotkey_env(Some("x11"), None, None).is_err());
        assert!(validate_linux_hotkey_env(None, None, Some("  ")).is_err());
        assert!(validate_linux_hotkey_env(Some("x11"), None, Some(":0")).is_ok());
        assert!(validate_linux_hotkey_env(None, None, Some(":0")).is_ok());
    }
}

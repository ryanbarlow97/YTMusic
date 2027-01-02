pub mod autostart;
pub mod awake;
pub mod clipboard;
pub mod companion;
pub mod discord;
pub mod hotkeys;
pub mod install;
pub mod lastfm;
pub mod links;
pub mod manager;
pub mod media_controls;
#[cfg(target_os = "windows")]
mod messages;
#[cfg(target_os = "linux")]
mod mpris;
pub mod notifications;
#[cfg(any(windows, target_os = "macos", test))]
pub mod screens;
#[cfg(target_os = "windows")]
mod smtc;
pub mod taskbar;
pub mod tray;
pub mod types;
pub mod updates;

pub use autostart::{is_autostart_enabled, set_autostart};
pub use clipboard::copy_picture;
pub use companion::{AuthorizedApp, CompanionConfig, CompanionHandle};
pub use discord::DiscordPresence;
pub use hotkeys::{HotkeyBridge, format_shortcut, parse_shortcut};
pub use lastfm::{
    LastFmScrobbler, disconnect as disconnect_lastfm, exchange_session, get_auth_token,
    has_credentials as has_lastfm_credentials, is_connected as is_lastfm_connected,
};
pub use manager::{IntegrationHandle, IntegrationManager};
pub use media_controls::MediaControlsBridge;
pub use notifications::Notifier;
pub use tray::TrayBridge;
pub use types::{IntegrationEvent, IntegrationHealth, PairingDecision};
pub use updates::{check_for_updates, is_newer_version};

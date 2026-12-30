use crate::autostart;
use crate::companion::{AuthorizedApp, CompanionHandle};
use crate::discord::DiscordPresence;
use crate::hotkeys::HotkeyBridge;
use crate::lastfm::LastFmScrobbler;
use crate::media_controls::MediaControlsBridge;
use crate::notifications::Notifier;
use crate::tray::TrayBridge;
use crate::types::{IntegrationEvent, IntegrationHealth, PairingDecision};
use tokio::sync::{mpsc, watch};
use ytmusic_core::{AppConfig, PlaybackState, PlayerSnapshot, TrayIconStyle};

/// Coordinates all optional cross-platform OS integrations with strict fault isolation:
/// an unavailable or failing OS integration logs a warning and surfaces status in
/// `IntegrationHealth`, never crashing or blocking the player.
pub struct IntegrationManager {
    event_tx: mpsc::UnboundedSender<IntegrationEvent>,
    snapshot_tx: watch::Sender<PlayerSnapshot>,
    media_controls: Option<MediaControlsBridge>,
    discord: DiscordPresence,
    tray: Option<TrayBridge>,
    notifier: Notifier,
    hotkeys: Option<HotkeyBridge>,
    lastfm: LastFmScrobbler,
    companion: Option<CompanionHandle>,
    companion_port: u16,
    health: IntegrationHealth,
    media_enabled: bool,
    discord_enabled: bool,
    discord_buttons: bool,
    notify_enabled: bool,
}

impl IntegrationManager {
    pub fn new(
        config: &AppConfig,
    ) -> (Self, mpsc::UnboundedReceiver<IntegrationEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (snapshot_tx, _) = watch::channel(PlayerSnapshot::default());
        let mut mgr = Self {
            event_tx,
            snapshot_tx,
            media_controls: None,
            discord: DiscordPresence::with_default_app_id(),
            tray: None,
            notifier: Notifier::new(),
            hotkeys: None,
            lastfm: LastFmScrobbler::from_settings(&config.integrations),
            companion: None,
            companion_port: config.integrations.companion_port,
            health: IntegrationHealth::default(),
            media_enabled: false,
            discord_enabled: false,
            discord_buttons: true,
            notify_enabled: false,
        };
        mgr.apply_config(config);
        (mgr, event_rx)
    }

    pub fn health(&self) -> &IntegrationHealth {
        &self.health
    }

    pub fn apply_config(&mut self, config: &AppConfig) {
        self.media_enabled = config.integrations.media_controls;
        self.discord_enabled = config.integrations.discord_presence;
        self.discord_buttons = config.integrations.discord_show_buttons;
        self.notify_enabled = config.playback.notify_on_track_change;

        // 1. OS Media Controls (MPRIS / SMTC / MediaRemote)
        if self.media_enabled {
            if self.media_controls.is_none() {
                match MediaControlsBridge::new(self.event_tx.clone()) {
                    Ok(bridge) => {
                        self.media_controls = Some(bridge);
                        self.health.media_controls = None;
                    }
                    Err(err) => {
                        tracing::info!("OS media controls unavailable: {err}");
                        self.health.media_controls = Some(err);
                    }
                }
            }
        } else if let Some(mut bridge) = self.media_controls.take() {
            bridge.detach();
            self.health.media_controls = None;
        }

        // 2. System Tray (pure-Rust ksni / Win32 / NSStatusBar)
        if let Some(tray) = self.tray.as_mut() {
            tray.set_style(config.appearance.tray_icon_style);
        } else {
            match TrayBridge::new(config.appearance.tray_icon_style, self.event_tx.clone()) {
                Ok(tray) => {
                    self.tray = Some(tray);
                    self.health.tray = None;
                }
                Err(err) => {
                    tracing::info!("System tray unavailable: {err}");
                    self.health.tray = Some(err);
                }
            }
        }

        // 3. Global Hotkeys
        let any_hotkey = config.hotkeys.play_pause.is_some()
            || config.hotkeys.next.is_some()
            || config.hotkeys.previous.is_some()
            || config.hotkeys.volume_up.is_some()
            || config.hotkeys.volume_down.is_some()
            || config.hotkeys.mute.is_some()
            || config.hotkeys.like.is_some()
            || config.hotkeys.dislike.is_some();

        if any_hotkey {
            if self.hotkeys.is_none() {
                match HotkeyBridge::new(self.event_tx.clone()) {
                    Ok(bridge) => {
                        self.hotkeys = Some(bridge);
                        self.health.hotkeys = None;
                    }
                    Err(err) => {
                        tracing::info!("Global hotkeys unavailable: {err}");
                        self.health.hotkeys = Some(err);
                    }
                }
            }
            if let Some(bridge) = self.hotkeys.as_mut() {
                let errs = bridge.sync(&config.hotkeys);
                self.health.hotkeys = if errs.is_empty() {
                    None
                } else {
                    Some(errs.join("; "))
                };
            }
        } else {
            self.hotkeys = None;
            self.health.hotkeys = None;
        }

        // 4. Last.fm configuration
        self.lastfm.configure(&config.integrations);
        self.health.lastfm = self.lastfm.last_error().map(ToString::to_string);

        // 5. Companion HTTP/WS Remote Server
        let want_companion = config.integrations.companion_server;
        let port_changed = self.companion_port != config.integrations.companion_port;
        if !want_companion || port_changed {
            if let Some(handle) = self.companion.take() {
                handle.stop();
            }
        }
        self.companion_port = config.integrations.companion_port;
        if want_companion {
            if let Some(handle) = self.companion.as_ref() {
                handle.set_allow_pairing(config.integrations.companion_allow_pairing);
            } else {
                match CompanionHandle::start(
                    config.integrations.companion_port,
                    config.integrations.companion_allow_pairing,
                    self.snapshot_tx.subscribe(),
                    self.event_tx.clone(),
                ) {
                    Ok(handle) => {
                        self.companion = Some(handle);
                        self.health.companion = None;
                    }
                    Err(err) => {
                        tracing::warn!("Companion server failed to start: {err}");
                        self.health.companion = Some(err);
                    }
                }
            }
        } else {
            self.health.companion = None;
        }
    }

    pub fn set_tray_style(&mut self, style: TrayIconStyle) {
        if let Some(tray) = self.tray.as_mut() {
            tray.set_style(style);
        }
    }

    pub fn sync_autostart(enabled: bool) -> Result<(), String> {
        autostart::set_autostart(enabled)
    }

    pub fn is_autostart_enabled() -> bool {
        autostart::is_autostart_enabled()
    }

    pub fn respond_companion_pairing(&self, code: &str, decision: PairingDecision) {
        if let Some(handle) = self.companion.as_ref() {
            handle.respond_pairing(code, decision);
        }
    }

    pub fn authorized_companion_apps(&self) -> Vec<AuthorizedApp> {
        self.companion
            .as_ref()
            .map(CompanionHandle::list_authorized_apps)
            .unwrap_or_default()
    }

    pub fn revoke_companion_app(&self, app_id: &str) {
        if let Some(handle) = self.companion.as_ref() {
            handle.revoke_token(app_id);
        }
    }

    /// Push a fresh player snapshot to all active OS integrations.
    pub async fn update_snapshot(&mut self, snapshot: &PlayerSnapshot) {
        let _ = self.snapshot_tx.send(snapshot.clone());

        if let Some(bridge) = self.media_controls.as_mut() {
            bridge.update(snapshot);
        }

        self.discord
            .update(snapshot, self.discord_enabled, self.discord_buttons);
        self.health.discord = self.discord.last_error();

        if let Some(tray) = self.tray.as_mut() {
            let title = snapshot.track.as_ref().map(|t| t.title.as_str());
            let playing = snapshot.state == PlaybackState::Playing;
            tray.update_playback(title, playing);
        }

        if self.notify_enabled
            && snapshot.state == PlaybackState::Playing
            && let Some(track) = snapshot.track.as_ref()
        {
            self.notifier.notify_track_change(track);
        }

        self.lastfm.update(snapshot).await;
        self.health.lastfm = self.lastfm.last_error().map(ToString::to_string);
    }

    pub fn shutdown(&mut self) {
        if let Some(mut bridge) = self.media_controls.take() {
            bridge.detach();
        }
        self.discord.shutdown();
        self.tray = None;
        self.hotkeys = None;
        if let Some(handle) = self.companion.take() {
            handle.stop();
        }
    }
}

impl Drop for IntegrationManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

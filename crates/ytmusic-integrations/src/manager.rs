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
    pub fn new(config: &AppConfig) -> (Self, mpsc::UnboundedReceiver<IntegrationEvent>) {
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
            || config.hotkeys.dislike.is_some()
            || config.hotkeys.shuffle.is_some()
            || config.hotkeys.repeat.is_some();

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
        if (!want_companion || port_changed)
            && let Some(handle) = self.companion.take()
        {
            handle.stop();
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

enum IntegrationCmd {
    ApplyConfig(Box<AppConfig>),
    UpdateSnapshot(Box<PlayerSnapshot>),
    RespondPairing {
        code: String,
        decision: PairingDecision,
    },
    RevokeCompanion(String),
    Shutdown,
}

#[derive(Default)]
struct SharedIntegrationState {
    health: IntegrationHealth,
    companion_apps: Vec<AuthorizedApp>,
}

/// Thread-safe (`Clone + Send + Sync`) handle owning an `IntegrationManager` on a
/// dedicated single-threaded OS worker thread so `!Send` platform handles (system tray,
/// global hotkeys) stay pinned to one thread while UI tasks never block.
#[derive(Clone)]
pub struct IntegrationHandle {
    cmd_tx: mpsc::UnboundedSender<IntegrationCmd>,
    shared: std::sync::Arc<std::sync::RwLock<SharedIntegrationState>>,
}

impl IntegrationHandle {
    pub fn spawn(config: &AppConfig) -> (Self, mpsc::UnboundedReceiver<IntegrationEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<IntegrationCmd>();
        let shared = std::sync::Arc::new(std::sync::RwLock::new(SharedIntegrationState::default()));
        let shared_worker = std::sync::Arc::clone(&shared);
        let initial_cfg = config.clone();

        let _ = std::thread::Builder::new()
            .name("ytmusic-integrations".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    tracing::warn!("failed to create integration worker runtime");
                    return;
                };
                rt.block_on(async move {
                    let (mut mgr, mut inner_rx) = IntegrationManager::new(&initial_cfg);
                    // Forward internal events out to app channel
                    let forward_tx = event_tx.clone();
                    let forwarder = tokio::spawn(async move {
                        while let Some(ev) = inner_rx.recv().await {
                            if forward_tx.send(ev).is_err() {
                                break;
                            }
                        }
                    });

                    sync_shared(&shared_worker, &mgr);

                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            IntegrationCmd::ApplyConfig(cfg) => {
                                mgr.apply_config(&cfg);
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::UpdateSnapshot(snap) => {
                                mgr.update_snapshot(&snap).await;
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::RespondPairing { code, decision } => {
                                mgr.respond_companion_pairing(&code, decision);
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::RevokeCompanion(app_id) => {
                                mgr.revoke_companion_app(&app_id);
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::Shutdown => {
                                mgr.shutdown();
                                break;
                            }
                        }
                    }

                    forwarder.abort();
                });
            });

        (Self { cmd_tx, shared }, event_rx)
    }

    pub fn apply_config(&self, config: &AppConfig) {
        let _ = self
            .cmd_tx
            .send(IntegrationCmd::ApplyConfig(Box::new(config.clone())));
    }

    pub fn update_snapshot(&self, snapshot: PlayerSnapshot) {
        let _ = self
            .cmd_tx
            .send(IntegrationCmd::UpdateSnapshot(Box::new(snapshot)));
    }

    pub fn respond_companion_pairing(&self, code: &str, decision: PairingDecision) {
        let _ = self.cmd_tx.send(IntegrationCmd::RespondPairing {
            code: code.to_string(),
            decision,
        });
    }

    pub fn revoke_companion_app(&self, app_id: &str) {
        let _ = self
            .cmd_tx
            .send(IntegrationCmd::RevokeCompanion(app_id.to_string()));
    }

    pub fn health(&self) -> IntegrationHealth {
        self.shared
            .read()
            .map(|s| s.health.clone())
            .unwrap_or_default()
    }

    pub fn authorized_companion_apps(&self) -> Vec<AuthorizedApp> {
        self.shared
            .read()
            .map(|s| s.companion_apps.clone())
            .unwrap_or_default()
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(IntegrationCmd::Shutdown);
    }
}

fn sync_shared(
    shared: &std::sync::Arc<std::sync::RwLock<SharedIntegrationState>>,
    mgr: &IntegrationManager,
) {
    if let Ok(mut guard) = shared.write() {
        guard.health = mgr.health().clone();
        guard.companion_apps = mgr.authorized_companion_apps();
    }
}

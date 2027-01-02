use crate::autostart;
use crate::companion::{AuthorizedApp, CompanionConfig, CompanionHandle};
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
    /// The window that the media panel of Windows belongs to.
    window: Option<isize>,
    discord: DiscordPresence,
    tray: Option<TrayBridge>,
    notifier: Notifier,
    hotkeys: Option<HotkeyBridge>,
    lastfm: LastFmScrobbler,
    companion: Option<CompanionHandle>,
    /// The port it was started with, and whether web pages may ask.
    companion_at: Option<(u16, bool)>,
    accepts_companions: bool,
    playlists: Vec<(String, String)>,
    health: IntegrationHealth,
    media_enabled: bool,
    discord_enabled: bool,
    discord_buttons: bool,
    notify_enabled: bool,
    tray_style: TrayIconStyle,
    is_dark: bool,
}

impl IntegrationManager {
    pub fn new(config: &AppConfig) -> (Self, mpsc::UnboundedReceiver<IntegrationEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (snapshot_tx, _) = watch::channel(PlayerSnapshot::default());
        let mut mgr = Self {
            discord: DiscordPresence::new(None, event_tx.clone()),
            event_tx,
            snapshot_tx,
            media_controls: None,
            window: None,
            tray: None,
            notifier: Notifier::new(),
            hotkeys: None,
            lastfm: LastFmScrobbler::from_settings(&config.integrations),
            companion: None,
            companion_at: None,
            accepts_companions: false,
            playlists: Vec::new(),
            health: IntegrationHealth::default(),
            media_enabled: false,
            discord_enabled: false,
            discord_buttons: true,
            notify_enabled: false,
            tray_style: config.appearance.tray_icon_style,
            is_dark: true,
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
        self.show_on_discord();

        // 1. OS Media Controls (MPRIS / SMTC / MediaRemote)
        if self.media_enabled {
            if self.media_controls.is_none() {
                let window = self.window.map(|window| window as *mut _);
                match MediaControlsBridge::with_hwnd(self.event_tx.clone(), window) {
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
        self.tray_style = config.appearance.tray_icon_style;
        if let Some(tray) = self.tray.as_mut() {
            tray.set_style(self.tray_style, self.is_dark);
        } else {
            match TrayBridge::new(self.tray_style, self.is_dark, self.event_tx.clone()) {
                Ok(tray) => {
                    self.tray = Some(tray);
                    self.health.tray = None;
                }
                Err(err) => {
                    tracing::info!("System tray unavailable: {err}");
                    self.health.tray = Some(err);
                }
            }
            let checked = IntegrationEvent::TrayChecked(self.health.tray.clone());
            let _ = self.event_tx.send(checked);
        }
        // Until the app has a window the media panel can have that of the icon, so once more from the top
        #[cfg(windows)]
        if self.window.is_none()
            && let Some(tray) = self.tray.as_ref()
        {
            self.window = Some(tray.window());
            return self.apply_config(config);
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

        // 5. Companion server
        let wanted = wanted_companion(config);
        if self.companion_at != wanted {
            self.companion = None;
            self.health.companion = None;
            self.companion_at = wanted;
        }
        if let Some((port, web_pages)) = wanted
            && self.companion.is_none()
        {
            let config = CompanionConfig::new(port, web_pages);
            let now = self.snapshot_tx.subscribe();
            match CompanionHandle::start(&config, now, self.event_tx.clone()) {
                Ok(server) => {
                    server.set_playlists(self.playlists.clone());
                    server.accept_new(self.accepts_companions);
                    self.companion = Some(server);
                    self.health.companion = None;
                }
                Err(why) => {
                    tracing::warn!("the companion server did not start: {why}");
                    self.health.companion = Some(why);
                }
            }
        }
    }

    /// A companion server that is to change has to let go of its port first.
    async fn change_config(&mut self, config: &AppConfig) {
        if self.companion_at != wanted_companion(config)
            && let Some(server) = self.companion.take()
        {
            server.end().await;
        }
        self.apply_config(config);
    }

    fn accept_companions(&mut self, on: bool) {
        self.accepts_companions = on;
        if let Some(server) = self.companion.as_ref() {
            server.accept_new(on);
        }
    }

    fn set_playlists(&mut self, playlists: Vec<(String, String)>) {
        if let Some(server) = self.companion.as_ref() {
            server.set_playlists(playlists.clone());
        }
        self.playlists = playlists;
    }

    /// Whether the desktop is dark, which the icon in the tray goes by.
    fn set_dark(&mut self, is_dark: bool) {
        self.is_dark = is_dark;
        if let Some(tray) = self.tray.as_mut() {
            tray.set_style(self.tray_style, is_dark);
        }
    }

    pub fn sync_autostart(enabled: bool, in_tray: bool) -> Result<(), String> {
        autostart::set_autostart(enabled, in_tray)
    }

    pub fn is_autostart_enabled() -> bool {
        autostart::is_autostart_enabled()
    }

    pub fn respond_companion_pairing(&self, code: &str, decision: PairingDecision) {
        if let Some(handle) = self.companion.as_ref() {
            handle.answer(code, decision);
        }
    }

    pub fn authorized_companion_apps(&self) -> Vec<AuthorizedApp> {
        self.companion
            .as_ref()
            .map(CompanionHandle::apps)
            .unwrap_or_default()
    }

    pub fn revoke_companion_app(&self, app_id: &str) {
        if let Some(handle) = self.companion.as_ref() {
            handle.forget(app_id);
        }
    }

    fn show_on_discord(&self) {
        let now = self.snapshot_tx.borrow();
        self.discord
            .update(&now, self.discord_enabled, self.discord_buttons);
    }

    /// Push a fresh player snapshot to all active OS integrations.
    pub async fn update_snapshot(&mut self, snapshot: &PlayerSnapshot) {
        // `send` would drop it while nobody listens
        self.snapshot_tx.send_replace(snapshot.clone());

        if let Some(bridge) = self.media_controls.as_mut() {
            bridge.update(snapshot);
        }

        self.show_on_discord();

        if let Some(tray) = self.tray.as_mut() {
            let playing = snapshot.state == PlaybackState::Playing;
            tray.update_playback(snapshot.track.as_ref(), playing);
        }

        if self.notify_enabled
            && snapshot.state == PlaybackState::Playing
            && let Some(track) = snapshot.track.as_ref()
        {
            self.notifier.song_plays(track);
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
        self.companion = None;
    }
}

/// At which port, and whether web pages may ask.
fn wanted_companion(config: &AppConfig) -> Option<(u16, bool)> {
    let config = &config.integrations;
    config
        .companion_server
        .then_some((config.companion_port, config.companion_web_pages))
}

impl Drop for IntegrationManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum IntegrationCmd {
    ApplyConfig(Box<AppConfig>),
    SystemIsDark(bool),
    UpdateSnapshot(Box<PlayerSnapshot>),
    TryDiscordAgain,
    RespondPairing {
        code: String,
        decision: PairingDecision,
    },
    RevokeCompanion(String),
    AcceptCompanions(bool),
    Window(isize, Box<AppConfig>),
    Playlists(Vec<(String, String)>),
    PlaylistCreated {
        id: String,
        title: String,
    },
    PlaylistDeleted(String),
    LastFmSession(Option<String>),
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
    event_tx: mpsc::UnboundedSender<IntegrationEvent>,
    cmd_tx: mpsc::UnboundedSender<IntegrationCmd>,
    shared: std::sync::Arc<std::sync::RwLock<SharedIntegrationState>>,
}

impl IntegrationHandle {
    pub fn spawn(config: &AppConfig) -> (Self, mpsc::UnboundedReceiver<IntegrationEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<IntegrationCmd>();
        let mut unknown = SharedIntegrationState::default();
        // Nothing may hide in the tray before it is known to be there
        unknown.health.tray = Some("Not looked for yet".into());
        let shared = std::sync::Arc::new(std::sync::RwLock::new(unknown));
        let shared_worker = std::sync::Arc::clone(&shared);
        let initial_cfg = config.clone();
        let events = event_tx.clone();

        let _ = std::thread::Builder::new()
            .name("ytmusic-integrations".into())
            .spawn(move || {
                // On Windows this thread has its messages to read, so another one waits for the network
                let mut rt = if cfg!(windows) {
                    tokio::runtime::Builder::new_multi_thread()
                } else {
                    tokio::runtime::Builder::new_current_thread()
                };
                let Ok(rt) = rt.worker_threads(1).enable_all().build() else {
                    tracing::warn!("failed to create integration worker runtime");
                    return;
                };
                let work = async move {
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
                                mgr.change_config(&cfg).await;
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::SystemIsDark(is_dark) => mgr.set_dark(is_dark),
                            IntegrationCmd::UpdateSnapshot(snap) => {
                                mgr.update_snapshot(&snap).await;
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::TryDiscordAgain => mgr.discord.try_again(),
                            IntegrationCmd::RespondPairing { code, decision } => {
                                mgr.respond_companion_pairing(&code, decision);
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::RevokeCompanion(app_id) => {
                                mgr.revoke_companion_app(&app_id);
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::AcceptCompanions(on) => mgr.accept_companions(on),
                            IntegrationCmd::Window(window, config) => {
                                mgr.window = Some(window);
                                // The panel went with the window before
                                mgr.media_controls = None;
                                mgr.change_config(&config).await;
                                let now = mgr.snapshot_tx.borrow().clone();
                                mgr.update_snapshot(&now).await;
                                sync_shared(&shared_worker, &mgr);
                            }
                            IntegrationCmd::Playlists(playlists) => mgr.set_playlists(playlists),
                            IntegrationCmd::PlaylistCreated { id, title } => {
                                if let Some(server) = mgr.companion.as_ref() {
                                    server.playlist_created(&id, &title);
                                }
                            }
                            IntegrationCmd::PlaylistDeleted(id) => {
                                if let Some(server) = mgr.companion.as_ref() {
                                    server.playlist_deleted(&id);
                                }
                            }
                            IntegrationCmd::LastFmSession(key) => mgr.lastfm.set_session_key(key),
                            IntegrationCmd::Shutdown => {
                                mgr.shutdown();
                                break;
                            }
                        }
                    }

                    forwarder.abort();
                };
                #[cfg(windows)]
                {
                    let _inside = rt.enter();
                    if let Err(error) = crate::messages::run(work) {
                        tracing::warn!("nothing goes to the desktop: {error}");
                    }
                }
                #[cfg(not(windows))]
                rt.block_on(work);
            });

        (
            Self {
                event_tx: events,
                cmd_tx,
                shared,
            },
            event_rx,
        )
    }

    pub fn apply_config(&self, config: &AppConfig) {
        let _ = self
            .cmd_tx
            .send(IntegrationCmd::ApplyConfig(Box::new(config.clone())));
    }

    /// Windows only: the handle of the main window, each time there is a new one.
    pub fn belongs_to(&self, window: isize, config: &AppConfig) {
        let config = Box::new(config.clone());
        let _ = self.cmd_tx.send(IntegrationCmd::Window(window, config));
    }

    /// Where what someone does in the desktop goes.
    pub fn events(&self) -> mpsc::UnboundedSender<IntegrationEvent> {
        self.event_tx.clone()
    }

    pub fn system_is_dark(&self, is_dark: bool) {
        let _ = self.cmd_tx.send(IntegrationCmd::SystemIsDark(is_dark));
    }

    pub fn update_snapshot(&self, snapshot: PlayerSnapshot) {
        let _ = self
            .cmd_tx
            .send(IntegrationCmd::UpdateSnapshot(Box::new(snapshot)));
    }

    pub fn try_discord_again(&self) {
        let _ = self.cmd_tx.send(IntegrationCmd::TryDiscordAgain);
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

    pub fn accept_companions(&self, on: bool) {
        let _ = self.cmd_tx.send(IntegrationCmd::AcceptCompanions(on));
    }

    /// Tells companions the ids and titles of the listener's playlists.
    pub fn set_playlists(&self, playlists: Vec<(String, String)>) {
        let _ = self.cmd_tx.send(IntegrationCmd::Playlists(playlists));
    }

    pub fn playlist_created(&self, id: String, title: String) {
        let created = IntegrationCmd::PlaylistCreated { id, title };
        let _ = self.cmd_tx.send(created);
    }

    pub fn playlist_deleted(&self, id: String) {
        let _ = self.cmd_tx.send(IntegrationCmd::PlaylistDeleted(id));
    }

    /// The key of who signed in to Last.fm, or none once they signed out.
    pub fn set_lastfm_session(&self, key: Option<String>) {
        let _ = self.cmd_tx.send(IntegrationCmd::LastFmSession(key));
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

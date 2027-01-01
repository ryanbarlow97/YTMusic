//! Which account the app is signed in with, and the YouTube Music page in a window of its own.

use super::*;
use ytmusic_auth::{SiteSession, run_site_window};
use ytmusic_core::Identity;

/// What comes from the window with the YouTube Music page.
#[derive(Debug, Clone)]
pub enum SiteNews {
    Session(SiteSession),
    Closed(Result<(), String>),
}

/// The window with the YouTube Music page.
pub(super) struct SiteWindow {
    closes: Arc<AtomicBool>,
    /// Who is signed in there, as far as it has said.
    who: Option<Identity>,
}

impl YtMusicApp {
    /// What comes of it counts only as long as the same account is signed in.
    pub(super) fn of_account(&self, task: Task<AppMessage>) -> Task<AppMessage> {
        let session = self.services.client.session();
        task.map(move |message| AppMessage::OfAccount(session, Box::new(message)))
    }

    /// Nothing that was fetched for one account may be shown for another.
    pub(super) fn forget_account(&mut self) {
        let _ = self.services.storage.clear_page_cache();
        self.pages.clear();
        self.ui.account = AccountInfo::default();
        self.ui.accounts.clear();
        self.ui.sidebar_library.playlists.clear();
        self.ui.sidebar_library.albums.clear();
        self.ui.sidebar_library.artists.clear();
        self.ui.sidebar_library.loading = false;
        self.ui.sidebar_library.filtering = false;
        self.ui.sidebar_library.filter.clear();
        self.ui.like_overrides.clear();
        self.services.integrations.set_playlists(Vec::new());
    }

    pub(super) fn identify_as(&mut self, identity: Identity) {
        self.services.client.set_identity(identity.clone());
        self.ui.config.identity = identity;
        self.persist_config();
    }

    pub(super) fn switch_account(&mut self, identity: Identity) -> Task<AppMessage> {
        if identity == self.ui.config.identity {
            return Task::none();
        }
        if self.ui.config.downloads.offline_mode {
            self.push_error_toast("Turn off Offline mode to switch accounts");
            return Task::none();
        }
        let mut accounts = std::mem::take(&mut self.ui.accounts);
        let chosen = accounts.iter().find(|account| account.identity == identity);
        if let Some(chosen) = chosen {
            self.push_info_toast(format!("Switched to {}", chosen.name));
        }
        self.close_site();
        self.identify_as(identity);
        let shown = self.show_account();
        self.ui.accounts.append(&mut accounts);
        shown
    }

    /// Fetches everything anew for who is signed in now.
    pub(super) fn show_account(&mut self) -> Task<AppMessage> {
        self.forget_account();
        self.ui.account.signed_in = true;
        let client = self.services.client.clone();
        Task::batch([
            self.of_account(Task::perform(
                services::fetch_account(client),
                AppMessage::AccountLoaded,
            )),
            self.refresh_current_route(false),
        ])
    }

    /// The account that was chosen may be gone from the session.
    pub(super) fn has_lost_account(&self, found: &AccountInfo) -> bool {
        !found.signed_in
            && self.services.client.is_signed_in()
            && self.ui.config.identity != Identity::default()
    }

    pub(super) fn open_site(&mut self) -> Task<AppMessage> {
        if !self.ui.has_site_window {
            let site = ytmusic_auth::YOUTUBE_MUSIC_URL.to_owned();
            return self.handle_ui(UiMessage::OpenUrlExternal(site));
        }
        if self.site_window.is_some() {
            self.push_info_toast("The YouTube Music page is open already");
            return Task::none();
        }
        let closes = Arc::new(AtomicBool::new(false));
        self.site_window = Some(SiteWindow {
            closes: Arc::clone(&closes),
            who: None,
        });
        let account = self.ui.config.identity.account;
        let cookies = self.services.client.cookie_header();
        let (tell, told) = tokio::sync::mpsc::unbounded_channel();
        let told = futures_util::stream::unfold(told, |mut told| async {
            Some((told.recv().await?, told))
        });
        let close = Arc::clone(&closes);
        let show = async move {
            let says = tell.clone();
            let says = move |session| {
                let _ = says.send(SiteNews::Session(session));
            };
            let shown = run_site_window(cookies, account, says, close).await;
            let _ = tell.send(SiteNews::Closed(shown.map_err(|why| why.to_string())));
        };
        let told = Task::run(told, move |news| {
            AppMessage::Site(Arc::clone(&closes), news)
        });
        Task::batch([told, Task::future(show).discard()])
    }

    /// What someone does in the app goes before what the page says from then on.
    pub(super) fn close_site(&mut self) {
        if let Some(window) = self.site_window.take() {
            window.closes.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn site_said(&mut self, news: SiteNews) -> Task<AppMessage> {
        let session = match news {
            SiteNews::Session(session) => session,
            SiteNews::Closed(result) => {
                self.site_window = None;
                if let Err(why) = result {
                    tracing::warn!("the YouTube Music page did not open: {why}");
                    self.push_error_toast("Could not open the YouTube Music page");
                }
                return Task::none();
            }
        };
        let SiteSession::SignedIn { cookies, identity } = session else {
            return self.sign_out();
        };
        let before = self.services.client.cookie_header();
        let before = before.as_deref().and_then(ytmusic_core::extract_sapisid);
        let is_same = before.as_ref() == Some(&cookies.sapisid);
        // The page may start with another channel than the app. Only picking one there counts.
        let window = self.site_window.as_mut();
        let was = window.and_then(|window| window.who.replace(identity.clone()));
        let is_picked = was.is_some_and(|was| was != identity);
        if let Err(why) = cookies.save_to_keyring() {
            tracing::warn!("could not save the renewed session: {why}");
        }
        let client = &self.services.client;
        client.set_cookie_header(Some(cookies.raw_header));
        if is_same && (!is_picked || identity == self.ui.config.identity) {
            return Task::none();
        }
        self.identify_as(identity);
        self.show_account()
    }

    pub(super) fn sign_out(&mut self) -> Task<AppMessage> {
        self.cancel_active_signin();
        let _ = AuthCookies::clear_keyring();
        self.services.client.set_cookie_header(None);
        self.identify_as(Identity::default());
        self.forget_account();
        self.push_info_toast("Signed out of YouTube Music");
        self.refresh_current_route(false)
    }
}

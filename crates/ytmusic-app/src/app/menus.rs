//! What the menus do that needs more than a line.

use super::*;
use ytmusic_ui::menus::{MenuPlaylists, rows_for_keys};
use ytmusic_ui::widgets::menu::step;

impl YtMusicApp {
    pub(super) fn show_playlists_in_menu(&mut self, show: bool) -> Task<AppMessage> {
        let signed_in = self.ui.account.signed_in;
        let Some(open) = self.ui.menu.as_mut() else {
            return Task::none();
        };
        if show == open.playlists.is_some() {
            return Task::none();
        }
        open.selected = None;
        open.playlists = show.then(MenuPlaylists::default);
        // Of several songs, YouTube is asked about the first
        let video_id = open.about.songs().into_iter().next();
        let Some(video_id) = video_id.filter(|_| show && signed_in) else {
            if let Some(playlists) = open.playlists.as_mut() {
                playlists.options = Some(Ok(Vec::new()));
            }
            return Task::none();
        };
        let client = self.services.client.clone();
        let wanted = video_id.clone();
        Task::perform(
            services::fetch_playlist_options_for_video(client, wanted),
            move |result| AppMessage::PlaylistOptionsLoaded {
                video_id: video_id.clone(),
                result,
            },
        )
    }

    pub(super) fn press_in_menu(&mut self) -> Task<AppMessage> {
        let Some(open) = self.ui.menu.as_ref() else {
            return Task::none();
        };
        let rows = rows_for_keys(&self.ui, open);
        // What was looked for is the first one
        let place = open.selected.or_else(|| {
            let looks = |playlists: &MenuPlaylists| !playlists.filter.trim().is_empty();
            let is_looked_for = open.playlists.as_ref().is_some_and(looks);
            is_looked_for.then(|| step(&rows, None, true)).flatten()
        });
        let row = place
            .and_then(|place| rows.get(place))
            .and_then(|entry| entry.row());
        match row.and_then(|row| row.on_press.clone()) {
            Some(message) => self.handle_ui(message),
            None => Task::none(),
        }
    }

    pub(super) fn handle_menu_key(&mut self, key: &Key) -> Task<AppMessage> {
        let Some(open) = self.ui.menu.as_ref() else {
            return Task::none();
        };
        match key.as_ref() {
            Key::Named(arrow @ (Named::ArrowDown | Named::ArrowUp)) => {
                let rows = rows_for_keys(&self.ui, open);
                let selected = step(&rows, open.selected, arrow == Named::ArrowDown);
                if let Some(open) = self.ui.menu.as_mut() {
                    open.selected = selected;
                }
                Task::none()
            }
            Key::Named(Named::Enter | Named::Space) => self.press_in_menu(),
            Key::Named(Named::ArrowRight) if open.playlists.is_none() => {
                let rows = rows_for_keys(&self.ui, open);
                let row = open.selected.and_then(|place| rows.get(place)?.row());
                if row.is_some_and(|row| row.leads_on) {
                    return self.show_playlists_in_menu(true);
                }
                Task::none()
            }
            Key::Named(Named::ArrowLeft) => self.show_playlists_in_menu(false),
            Key::Named(Named::Tab) => {
                self.ui.menu = None;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Puts all songs of an album or a playlist into the queue.
    pub(super) fn queue_list(&mut self, item: Item, next: bool) -> Task<AppMessage> {
        if self.ui.config.downloads.offline_mode {
            self.push_error_toast("Turn off Offline mode to add this to the queue.");
            return Task::none();
        }
        let list = item.playlist_id.as_deref();
        let known = list.and_then(|id| self.known_list(id));
        let of_list = || {
            Some(BrowseTarget {
                id: format!("VL{}", normalize_playlist_id(list?)),
                params: None,
                kind: None,
            })
        };
        let Some(target) = item.browse.clone().or_else(of_list) else {
            return Task::none();
        };
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let route = Route::Browse { target };
        let title = item.title;
        Task::perform(
            services::fetch_list_for_queue(client, storage, known, route),
            move |items| AppMessage::ListForQueue {
                title: title.clone(),
                next,
                items,
            },
        )
    }

    pub(super) fn put_list_in_queue(
        &mut self,
        title: &str,
        next: bool,
        items: Result<Vec<QueueItem>, String>,
    ) -> Task<AppMessage> {
        let mut items = match items {
            Ok(items) if items.is_empty() => {
                self.push_info_toast("Nothing in here can be queued");
                return Task::none();
            }
            Ok(items) => items,
            Err(reason) => {
                self.push_error_toast(format!("Could not add to the queue. {reason}"));
                return Task::none();
            }
        };
        for item in &mut items {
            self.enrich_track_local(&mut item.track);
        }
        let was_empty = self.queue.is_empty();
        if next {
            for item in items.into_iter().rev() {
                self.queue.play_next(item);
            }
        } else {
            for item in items {
                self.queue.add_to_queue(item);
            }
        }
        if was_empty {
            return self.handle_ui(UiMessage::PlayQueueIndex(0));
        }
        self.sync_queue_to_ui();
        self.push_info_toast(if next {
            format!("Playing next: {title}")
        } else {
            format!("Added to queue: {title}")
        });
        self.push_integration_snapshot()
    }

    pub(super) fn toggle_song_in_library(&mut self, item: Item) -> Task<AppMessage> {
        if !self.require_signed_in_toast("save songs") {
            return Task::none();
        }
        let Some((add, remove)) = item.library_tokens.clone() else {
            return Task::none();
        };
        let saved = item.in_library != Some(true);
        self.mark_in_library(&item, saved);
        let client = self.services.client.clone();
        let token = if saved { add } else { remove };
        Task::perform(
            async move {
                let result = client.library_feedback(&token).await;
                result.map_err(|error| error.to_string())
            },
            move |result| AppMessage::SongInLibrary {
                item: item.clone(),
                saved,
                result,
            },
        )
    }

    /// On the page that is open.
    pub(super) fn mark_in_library(&mut self, item: &Item, saved: bool) {
        let sections = self.ui.current_page.iter_mut();
        let items = sections.flat_map(|page| &mut page.sections);
        for listed in items.flat_map(|section| &mut section.items) {
            if listed.video_id.is_some() && listed.video_id == item.video_id {
                listed.in_library = Some(saved);
            }
        }
    }
}

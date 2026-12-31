//! What can be done with several songs at once.

use super::*;
use ytmusic_ui::menus::MenuAbout;

impl YtMusicApp {
    pub(super) fn shown_keys(&self) -> Vec<String> {
        let shown = self.ui.shown_songs();
        shown.into_iter().map(|item| item.key.clone()).collect()
    }

    /// The menu of a song that was picked is about all that were.
    pub(super) fn menu_of_selection(&mut self, about: MenuAbout) -> MenuAbout {
        match about {
            MenuAbout::Item(item) if self.ui.selection.has(&item) => {
                let songs: Vec<_> = self.ui.selected_songs().into_iter().cloned().collect();
                if songs.len() > 1 {
                    MenuAbout::Several(songs)
                } else {
                    MenuAbout::Item(item)
                }
            }
            about => {
                self.ui.selection.clear();
                about
            }
        }
    }

    pub(super) fn queue_songs(&mut self, items: &[Item], next: bool) -> Task<AppMessage> {
        let queued = items.iter().filter_map(QueueManager::queue_item_from_item);
        let queued: Vec<_> = queued.collect();
        let title = format!("{} tracks", queued.len());
        self.put_list_in_queue(&title, next, Ok(queued))
    }

    pub(super) fn download_songs(&mut self, items: &[Item]) -> Task<AppMessage> {
        if self.ui.config.downloads.offline_mode {
            self.push_error_toast("Turn off Offline mode to download new tracks.");
            return Task::none();
        }
        let mut count = 0;
        for request in items.iter().filter_map(download_track_request_from_item) {
            if self.ui.is_track_downloaded(&request.video_id) {
                continue;
            }
            match self.services.downloads.enqueue_track(request) {
                Ok(()) => count += 1,
                Err(reason) => {
                    self.push_error_toast(format!("Download failed: {reason}"));
                    return Task::none();
                }
            }
        }
        self.push_info_toast(match count {
            0 => "These are downloaded already".to_owned(),
            1 => "Downloading 1 track".to_owned(),
            count => format!("Downloading {count} tracks"),
        });
        Task::none()
    }

    pub(super) fn like_songs(&mut self, items: &[Item]) -> Task<AppMessage> {
        if !self.require_signed_in_toast("rate songs") {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for item in items {
            let Some(id) = song_id(item) else { continue };
            let listed = item.like_status.unwrap_or(LikeStatus::Unknown);
            if self.ui.effective_like(id, listed) != LikeStatus::Like {
                tasks.push(self.rate_video(id.to_owned(), LikeStatus::Like));
            }
        }
        batch_tasks(tasks)
    }

    pub(super) fn drop_songs(&mut self, items: &[Item], target: DropTarget) -> Task<AppMessage> {
        let ids = items.iter().filter_map(song_id).map(str::to_owned);
        let video_ids: Vec<_> = ids.collect();
        match target {
            DropTarget::NewPlaylist => {
                self.handle_ui(UiMessage::OpenCreatePlaylistModal(video_ids))
            }
            // Songs get in there by being liked
            DropTarget::Playlist { id, .. } if id == "LM" => self.like_songs(items),
            DropTarget::Playlist { id, title } => {
                if !self.require_signed_in_toast("add songs to playlists") {
                    return Task::none();
                }
                let addition = PlaylistAddition {
                    playlist_id: id,
                    title,
                    video_ids,
                };
                self.add_to_playlist(addition, false)
            }
            DropTarget::QueueEnd => self.queue_songs(items, false),
            DropTarget::Queue(place) => {
                let queued = items.iter().filter_map(QueueManager::queue_item_from_item);
                let mut queued: Vec<_> = queued.collect();
                for item in &mut queued {
                    self.enrich_track_local(&mut item.track);
                }
                let title = format!("{} tracks", queued.len());
                for item in queued.into_iter().rev() {
                    self.queue.insert(item, place);
                }
                self.sync_queue_to_ui();
                self.push_info_toast(format!("Added to queue: {title}"));
                self.push_integration_snapshot()
            }
            DropTarget::Cover => Task::none(),
        }
    }
}

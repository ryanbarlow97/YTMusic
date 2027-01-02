//! Starting songs and lists, what comes after them, and what happens when one of them cannot be played.

use super::*;

/// Whether YouTube has to be asked what comes after a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Upcoming {
    Known,
    /// With the parameters of the link it was started from.
    Ask(Option<String>),
}

/// How the queue goes on beyond the songs that are in it.
#[derive(Debug, Default)]
pub(super) struct Growth {
    /// Changes with every new queue, so that songs meant for the last one do not end up in it.
    pub(super) queue: u64,
    /// For the next part of a list that YouTube hands out in parts.
    pub(super) token: Option<String>,
    /// The first songs are being asked for, together with what belongs to the song that is played.
    pub(super) asked: bool,
    pub(super) loading: bool,
    /// The last song that a radio was asked for.
    seed: Option<String>,
    /// It ends where it ends, as with downloads.
    is_closed: bool,
    /// The last song is over, and the next one plays as soon as it is known.
    pub(super) wants_next: bool,
}

impl Growth {
    pub(super) fn of(queue: u64) -> Self {
        Self {
            queue,
            ..Self::default()
        }
    }
}

/// The song that the player goes on with by itself when this one is over.
#[derive(Debug)]
pub(super) struct NextUp {
    /// The number it goes by from then on.
    generation: u64,
    video_id: String,
    fade_secs: u8,
    /// Where it is played from, once that is known.
    source: Option<(AudioSource, Option<ResolvedStream>)>,
}

/// So many songs in a row may turn out not to be playable.
const MOST_UNPLAYABLE: u32 = 5;

impl YtMusicApp {
    pub(super) fn play_catalog_item(
        &mut self,
        item: Item,
        context_items: Arc<[Item]>,
        playlist_id: Option<String>,
    ) -> Task<AppMessage> {
        let Some(track) = QueueManager::track_from_item(&item) else {
            if let Some(ep) = item.play {
                return self.play_watch_endpoint(ep, true);
            }
            return Task::none();
        };

        // Only a list goes on with its own songs. Anywhere else it is YouTube that knows what fits.
        if playlist_id.is_none() && !self.ui.config.downloads.offline_mode {
            let (list, params) = match item.play {
                Some(ep) if ep.playlist_id.is_some() => (ep.playlist_id, ep.params),
                _ => (Some(format!("RDAMVM{}", track.id)), None),
            };
            let queued = vec![QueueItem {
                track: track.clone(),
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }];
            let upcoming = Upcoming::Ask(params);
            return self.start_playback(track, Some(queued), Some(0), list, true, upcoming);
        }

        let mut queued: Vec<QueueItem> = context_items
            .iter()
            .filter_map(QueueManager::queue_item_from_item)
            .collect();
        for entry in &mut queued {
            self.enrich_track_local(&mut entry.track);
        }
        let is_clicked = |entry: &QueueItem| {
            entry.track.id == track.id && entry.set_video_id == item.set_video_id
        };
        let place = queued.iter().position(is_clicked).unwrap_or_else(|| {
            let first = QueueItem {
                track: track.clone(),
                set_video_id: item.set_video_id.clone(),
                counterpart_id: None,
                is_automix: false,
            };
            queued.insert(0, first);
            0
        });

        let list = playlist_id.or_else(|| track.playlist_id.clone());
        let rest = self.rest_of_open_list(list.as_deref());
        let playing = self.start_playback(
            track,
            Some(queued),
            Some(place),
            list,
            true,
            Upcoming::Ask(None),
        );
        Task::batch([playing, self.load_rest_of(rest)])
    }

    pub(super) fn play_watch_endpoint(
        &mut self,
        ep: WatchEndpoint,
        autoplay: bool,
    ) -> Task<AppMessage> {
        let playlist_id = ep
            .playlist_id
            .as_deref()
            .map(|id| normalize_playlist_id(id).to_owned());

        if let Some(video_id) = ep.video_id.clone().filter(|id| !id.is_empty()) {
            let sections = self.ui.current_page.iter().flat_map(|page| &page.sections);
            let known = sections
                .flat_map(|section| &section.items)
                .filter(|item| item.video_id.as_deref() == Some(video_id.as_str()))
                .find_map(QueueManager::track_from_item);
            let track = known
                .or_else(|| {
                    let download = self.ui.downloads.tracks.get(&video_id)?;
                    Some(self.track_from_downloaded(download, playlist_id.as_deref()))
                })
                .unwrap_or_else(|| Track {
                    id: video_id,
                    title: UNNAMED.to_owned(),
                    author: String::new(),
                    artists: Vec::new(),
                    album: None,
                    channel_id: None,
                    duration_seconds: 0,
                    thumbnails: Vec::new(),
                    like_status: LikeStatus::Unknown,
                    video_type: VideoType::MusicAudio,
                    is_live: false,
                    local_path: None,
                    local_cover_path: None,
                    playlist_id: playlist_id.clone(),
                });
            let queued = vec![QueueItem {
                track: track.clone(),
                set_video_id: None,
                counterpart_id: None,
                is_automix: false,
            }];
            let list = playlist_id.or_else(|| Some(format!("RDAMVM{}", track.id)));
            let upcoming = Upcoming::Ask(ep.params);
            return self.start_playback(track, Some(queued), Some(0), list, autoplay, upcoming);
        }

        let Some(playlist_id) = playlist_id else {
            return Task::none();
        };
        // A list that was open lately starts at once
        if autoplay && let Some(page) = self.known_list(&playlist_id) {
            let shuffle = page
                .header
                .as_ref()
                .and_then(|header| header.shuffle.as_ref());
            let is_shuffled =
                ep.params.is_some() && shuffle.is_some_and(|shuffle| shuffle.params == ep.params);
            return self.play_list(&page, is_shuffled);
        }

        self.playback_gen = self.new_number();
        let generation = self.playback_gen;
        self.next_up = None;
        self.settler.expect_playlist(playlist_id.clone());
        // Nothing of the last song is heard while the list loads
        self.services.audio.send(AudioCommand::Stop);
        self.looking_up = false;
        self.sound_found = false;
        self.pending_stream_autoplay = autoplay;
        self.pending_playlist_start = Some(playlist_id.clone());
        self.ui.player.state = if autoplay {
            PlaybackState::Loading
        } else {
            PlaybackState::Paused
        };
        let client = self.services.client.clone();
        Task::perform(
            services::fetch_queue_for_watch(client, None, Some(playlist_id), ep.params),
            move |parsed| AppMessage::QueueLoaded {
                generation,
                parsed: parsed.unwrap_or_default(),
            },
        )
    }

    /// The page of an album or a playlist, if it is open or was lately.
    pub(super) fn known_list(&self, playlist_id: &str) -> Option<Page> {
        let open = self.ui.current_page.as_ref();
        open.filter(|page| is_list(page, playlist_id))
            .or_else(|| self.pages.find(|page| is_list(page, playlist_id)))
            .cloned()
    }

    pub(super) fn play_current_collection(&mut self, shuffle: bool) -> Task<AppMessage> {
        let Some(page) = self.ui.current_page.clone() else {
            return Task::none();
        };
        let header = page.header.as_ref();
        if header.is_some_and(|header| header.kind.is_collection()) && !page.tracks().is_empty() {
            return self.play_list(&page, shuffle);
        }
        let endpoint = header.and_then(|header| {
            let shuffled = header.shuffle.clone().filter(|_| shuffle);
            shuffled.or_else(|| header.play.clone())
        });
        match endpoint {
            Some(endpoint) => self.play_watch_endpoint(endpoint, true),
            None => self.play_list(&page, shuffle),
        }
    }

    fn play_list(&mut self, page: &Page, shuffle: bool) -> Task<AppMessage> {
        let header = page.header.as_ref();
        let playlist_id = header.and_then(|header| {
            let of_play = || header.play.as_ref()?.playlist_id.clone();
            header.playlist_id.clone().or_else(of_play)
        });
        let mut queued: Vec<QueueItem> = page
            .tracks()
            .iter()
            .filter_map(QueueManager::queue_item_from_item)
            .collect();
        for entry in &mut queued {
            self.enrich_track_local(&mut entry.track);
        }
        if queued.is_empty() {
            return Task::none();
        }

        self.growth = Growth::of(self.growth.queue + 1);
        self.queue.set_queue(queued, None, playlist_id.clone());
        if shuffle {
            self.queue.toggle_shuffle(current_entropy_seed());
        }
        let first = self.queue.items[0].track.clone();
        // Before it starts, or a short list would go on with a radio
        let rest = self.load_rest_of(Some(page.clone()));
        let playing = self.start_playback(first, None, Some(0), playlist_id, true, Upcoming::Known);
        Task::batch([rest, playing])
    }

    /// The open page if it is that list, in its own order, and has more songs than it shows.
    fn rest_of_open_list(&self, playlist_id: Option<&str>) -> Option<Page> {
        let page = self.ui.current_page.as_ref()?;
        let as_it_is =
            self.ui.collection.filter.is_empty() && self.ui.collection.sort == TrackSort::default();
        (as_it_is && is_list(page, playlist_id?)).then(|| page.clone())
    }

    /// Puts the songs of a long list into the queue that its page has not loaded yet.
    fn load_rest_of(&mut self, page: Option<Page>) -> Task<AppMessage> {
        let Some(page) = page.filter(|page| page.more_tracks().is_some()) else {
            return Task::none();
        };
        if self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        self.growth.loading = true;
        let queue = self.growth.queue;
        let had = page.tracks().len();
        let client = self.services.client.clone();
        Task::perform(
            async move {
                let (whole, error) = services::fetch_whole_list(client, page).await;
                if let Some(error) = error {
                    tracing::warn!("The rest of the list could not be loaded: {error}");
                }
                let rest = whole.tracks().iter().skip(had);
                rest.filter_map(QueueManager::queue_item_from_item)
                    .collect()
            },
            move |items| AppMessage::QueueGrew {
                queue,
                items,
                token: None,
            },
        )
    }

    /// Gets more songs when only a few are left, so that the music does not stop.
    pub(super) fn grow_queue(&mut self) -> Task<AppMessage> {
        const LEFT: usize = 4;
        let growth = &self.growth;
        if growth.is_closed || growth.asked || growth.loading {
            return Task::none();
        }
        let current = self.queue.current_index.map_or(0, |current| current + 1);
        let Some(last) = self.queue.items.last() else {
            return Task::none();
        };
        if self.queue.len().saturating_sub(current) > LEFT
            || self.ui.config.downloads.offline_mode
            || self.verify_dir.is_some()
        {
            return Task::none();
        }

        let token = growth.token.clone();
        let seed = last.track.id.clone();
        let is_automix = token.is_none() || last.is_automix;
        // A list that is repeated has no use for other songs, and an episode has no radio
        let is_done = self.queue.repeat == RepeatMode::All
            || growth.seed.as_ref() == Some(&seed)
            || is_podcast_track(&last.track);
        if token.is_none() && is_done {
            return Task::none();
        }
        if token.is_none() {
            self.growth.seed = Some(seed.clone());
        }
        self.growth.loading = true;
        let queue = self.growth.queue;
        let client = self.services.client.clone();
        Task::perform(
            services::fetch_more_songs(client, token, seed),
            move |(mut items, token)| {
                for item in &mut items {
                    item.is_automix = is_automix;
                }
                AppMessage::QueueGrew {
                    queue,
                    items,
                    token,
                }
            },
        )
    }

    pub(super) fn queue_grew(
        &mut self,
        queue: u64,
        mut items: Vec<QueueItem>,
        token: Option<String>,
    ) -> Task<AppMessage> {
        if queue != self.growth.queue {
            return Task::none();
        }
        self.growth.loading = false;
        self.growth.token = token;
        // A radio begins with songs that have just been played
        let known: HashSet<String> = self
            .queue
            .items
            .iter()
            .map(|item| item.track.id.clone())
            .collect();
        items.retain(|item| !item.is_automix || !known.contains(&item.track.id));
        for item in &mut items {
            self.enrich_track_local(&mut item.track);
        }
        let more = items.len();
        self.queue.extend(items, current_entropy_seed());
        tracing::debug!("{more} more songs in the queue, {} now", self.queue.len());
        self.sync_queue_to_ui();
        let mut tasks = Vec::new();
        self.enqueue_track_cover_and_queue_images(&mut tasks);
        tasks.push(self.go_on_if_waiting());
        batch_tasks(tasks)
    }

    /// At the end of the queue: plays on once there is more.
    pub(super) fn wait_for_next(&mut self) -> Task<AppMessage> {
        let growing = self.grow_queue();
        if self.growth.loading || self.growth.asked {
            self.growth.wants_next = true;
        }
        growing
    }

    pub(super) fn go_on_if_waiting(&mut self) -> Task<AppMessage> {
        if !std::mem::take(&mut self.growth.wants_next) {
            return Task::none();
        }
        match self.queue.step_next().cloned() {
            Some(next) => self.play_queued(next),
            None => Task::none(),
        }
    }

    /// Plays a song of the queue that the queue is at already.
    fn play_queued(&mut self, next: QueueItem) -> Task<AppMessage> {
        let place = self.queue.current_index;
        let list = self.queue.playlist_id.clone();
        self.start_playback(next.track, None, place, list, true, Upcoming::Known)
    }

    /// Downloads play from first to last and then end, as in Electron.
    pub(super) fn play_downloads(
        &mut self,
        queued: Vec<QueueItem>,
        place: usize,
        shuffle: bool,
        collection_id: Option<&str>,
    ) -> Task<AppMessage> {
        let list = collection_id.map(str::to_owned);
        self.growth = Growth {
            is_closed: true,
            ..Growth::of(self.growth.queue + 1)
        };
        self.queue.set_queue(queued, Some(place), list.clone());
        if shuffle {
            self.queue.current_index = None;
            self.queue.toggle_shuffle(current_entropy_seed());
            self.queue.current_index = Some(0);
        }
        let Some(first) = self.queue.current().cloned() else {
            return Task::none();
        };
        let place = self.queue.current_index;
        self.start_playback(first.track, None, place, list, true, Upcoming::Known)
    }

    // -----------------------------------------------------------------------
    // From one song to the next
    // -----------------------------------------------------------------------

    /// Has the player open the next song shortly before this one is over, so that it can go straight into it.
    pub(super) fn prepare_next(&mut self) -> Task<AppMessage> {
        let wanted = self.song_to_prepare();
        let fade_secs = self.fade_wanted();
        if wanted.as_ref() == self.next_up.as_ref().map(|next| &next.video_id) {
            if let Some(next) = self.next_up.as_mut()
                && next.fade_secs != fade_secs
            {
                next.fade_secs = fade_secs;
                self.send_next();
            }
            return Task::none();
        }
        self.forget_next();
        let Some(video_id) = wanted else {
            return Task::none();
        };
        let generation = self.new_number();
        self.next_up = Some(NextUp {
            generation,
            video_id: video_id.clone(),
            fade_secs,
            source: None,
        });
        let finder = self.stream_finder();
        let is_skipping = self.ui.config.playback.skip_non_music;
        let found = async move {
            let marks = async {
                if is_skipping && !finder.client.is_offline() {
                    let http = finder.client.http_client().clone();
                    let _ = services::find_marks(http, video_id.clone()).await;
                }
            };
            tokio::join!(finder.sound(video_id.clone()), marks).0
        };
        Task::perform(found, move |result| AppMessage::NextFound {
            generation,
            result,
        })
    }

    /// For how many seconds the song is to fade into the next one. One whose video is watched plays to its end.
    fn fade_wanted(&self) -> u8 {
        let secs = self.ui.config.playback.crossfade_secs;
        if secs > 0 && !self.is_video_seen() && self.queue.may_fade() {
            secs
        } else {
            0
        }
    }

    /// Tells the player of the next song, if it is known where that is played from.
    fn send_next(&self) {
        if let Some(next) = self.next_up.as_ref()
            && let Some((source, _)) = next.source.as_ref()
        {
            let track = self.queue.next_item().map(|item| &item.track);
            let track = track.filter(|track| track.id == next.video_id);
            let song = NextSong {
                generation: next.generation,
                source: source.clone(),
                start_secs: track.map_or(0.0, |track| self.music_start_of(track)),
                fade_secs: next.fade_secs,
            };
            self.services
                .audio
                .send(AudioCommand::PreloadNext(Some(song)));
        }
    }

    /// Has the next song looked up again, when its turn is near.
    pub(super) fn forget_next(&mut self) {
        if self.next_up.take().is_some() {
            self.services.audio.send(AudioCommand::PreloadNext(None));
        }
    }

    /// Which song may follow on this one by itself, once that is near.
    fn song_to_prepare(&self) -> Option<String> {
        /// Even a slow connection has it by then.
        const AHEAD_SECS: f64 = 25.0;
        let player = &self.ui.player;
        let music_until = |secs| player.music_before(secs);
        let left = music_until(player.duration_secs) - music_until(player.position_secs);
        let ahead = AHEAD_SECS + f64::from(self.ui.config.playback.crossfade_secs);
        let is_near = left <= ahead * f64::from(self.ui.config.sound.speed.max(1.0));
        let stays = self.ab_loop.is_active() || self.sleep.mode == SleepMode::EndOfTrack;
        let may_follow = self.sound_found
            && player.duration_secs > 0.0
            && (is_near || self.next_up.is_some())
            && !stays;
        let next = self.queue.next_item().filter(|_| may_follow)?;
        (!next.track.is_live).then(|| next.track.id.clone())
    }

    pub(super) fn next_found(
        &mut self,
        generation: u64,
        result: Result<(AudioSource, Option<ResolvedStream>), String>,
    ) {
        let Some(next) = self.next_up.as_mut() else {
            return;
        };
        if next.generation != generation {
            return;
        }
        match result {
            Ok(found) => {
                next.source = Some(found);
                self.send_next();
            }
            // It is looked up again when its turn comes, and then it is told what is wrong
            Err(reason) => tracing::debug!("The next song cannot be prepared: {reason}"),
        }
    }

    /// The player went on by itself. What is heard is the next song already.
    pub(super) fn next_began(&mut self, generation: u64) -> Task<AppMessage> {
        let wanted = self.queue.next_item().map(|next| &next.track.id);
        let next = self
            .next_up
            .take()
            .filter(|next| next.generation == generation && Some(&next.video_id) == wanted);
        let Some((next, item)) = next.and_then(|next| Some((next, self.queue.advance()?.clone())))
        else {
            // The queue has changed in the very last moment
            self.services.audio.send(AudioCommand::Stop);
            self.sound_found = false;
            return self.song_ended();
        };

        tracing::debug!("{} follows by itself", next.video_id);
        self.end_play();
        self.playback_gen = generation;
        self.pending_stream_autoplay = true;
        self.ui.player.state = PlaybackState::Playing;
        self.last_play_tick = Some(Instant::now());
        let mut track = item.track;
        self.enrich_track_local(&mut track);
        let list = self.queue.playlist_id.clone();
        let shown = self.show_song(track, list);

        if let Some((source, resolved)) = next.source {
            self.show_source(&next.video_id, source.is_local(), resolved);
        }
        let video = self.video_source();
        self.send_video(video);
        let mut tasks = vec![
            shown,
            self.fetch_video_if_missing(),
            self.grow_queue(),
            self.want_related(),
        ];
        if self.sleeps_now() {
            tasks.push(self.pause());
        }
        tasks.push(self.push_integration_snapshot());
        batch_tasks(tasks)
    }

    pub(super) fn song_ended(&mut self) -> Task<AppMessage> {
        self.flush_pending_play_record();

        if self.sleeps_now() {
            return self.pause();
        }

        if let Some(next) = self.queue.advance().cloned() {
            return self.play_queued(next);
        }

        self.ui.player.state = PlaybackState::Stopped;
        self.ui.player.position_secs = 0.0;
        self.keep_place(0.0);
        let wait = self.wait_for_next();
        Task::batch([wait, self.push_integration_snapshot()])
    }

    /// Whether the music was to stop after the song that has just ended.
    fn sleeps_now(&mut self) -> bool {
        let sleeps = self.sleep.on_track_ended();
        if sleeps {
            self.ui.sound.sleep_left = None;
            self.ui.sound.sleep_end_of_track = false;
        }
        sleeps
    }

    // -----------------------------------------------------------------------
    // Playing and pausing
    // -----------------------------------------------------------------------

    pub(super) fn toggle_play_pause(&mut self) -> Task<AppMessage> {
        if self.ui.is_playing() {
            self.pause()
        } else {
            self.resume()
        }
    }

    pub(super) fn pause(&mut self) -> Task<AppMessage> {
        if let Some(since) = self.last_play_tick.take() {
            self.accumulated_play_secs += since.elapsed().as_secs_f64().min(2.0);
        }
        self.pending_stream_autoplay = false;
        self.growth.wants_next = false;
        self.ui.player.state = PlaybackState::Paused;
        self.services.audio.send(AudioCommand::Pause);
        self.keep_place(0.0);
        self.push_integration_snapshot()
    }

    pub(super) fn resume(&mut self) -> Task<AppMessage> {
        if self.ui.player.state == PlaybackState::Stopped {
            let next = self.queue.current().or(self.queue.items.first()).cloned();
            let Some(next) = next else {
                return Task::none();
            };
            self.queue.current_index.get_or_insert(0);
            // One that could not be played goes on where it was
            let player = &self.ui.player;
            let is_same = |track: &Track| track.id == next.track.id;
            let (place, duration) = if player.track.as_ref().is_some_and(is_same) {
                (player.position_secs, player.duration_secs)
            } else {
                (0.0, 0.0)
            };
            let playing = self.play_queued(next);
            return Task::batch([playing, self.go_on_at(place, duration)]);
        }
        self.pending_stream_autoplay = true;
        if self.sound_found && self.sound_opened {
            self.ui.player.state = PlaybackState::Playing;
            self.last_play_tick = Some(Instant::now());
            self.services.audio.send(AudioCommand::Play);
            return self.push_integration_snapshot();
        }
        self.ui.player.state = PlaybackState::Loading;
        let mut tasks = vec![self.push_integration_snapshot()];
        if self.sound_found {
            self.services.audio.send(AudioCommand::Play);
        } else if !self.looking_up && self.pending_playlist_start.is_none() {
            self.sound_repairs = 0;
            tasks.push(self.find_sound());
        }
        batch_tasks(tasks)
    }

    // -----------------------------------------------------------------------
    // Where the sound comes from
    // -----------------------------------------------------------------------

    pub(super) fn find_sound(&mut self) -> Task<AppMessage> {
        let Some(video_id) = self.ui.player.track.as_ref().map(|track| track.id.clone()) else {
            return Task::none();
        };
        self.looking_up = true;
        let generation = self.playback_gen;
        let finder = self.stream_finder();
        let wanted = video_id.clone();
        Task::perform(async move { finder.sound(wanted).await }, move |result| {
            AppMessage::StreamResolved {
                generation,
                video_id: video_id.clone(),
                result,
            }
        })
    }

    /// The sound could not be found, or broke off. It is looked up again and goes on where it was. When that
    /// does not help, the next song plays.
    pub(super) fn sound_trouble(&mut self, reason: String) -> Task<AppMessage> {
        tracing::warn!("The sound is lost: {reason}");
        // An address may have run out. If there is none to be had, asking once more is enough.
        let mut tries = 1;
        if self.sound_found {
            tries = 2;
            self.sound_found = false;
            self.pending_stream_autoplay = self.ui.is_playing();
            let is_live = self
                .ui
                .player
                .track
                .as_ref()
                .is_some_and(|track| track.is_live);
            self.pending_stream_start_secs = if is_live {
                0.0
            } else {
                self.ui.player.position_secs
            };
            // It has been fine for a while
            if self.accumulated_play_secs > 30.0 {
                self.sound_repairs = 0;
            }
        }
        let Some(video_id) = self.ui.player.track.as_ref().map(|track| track.id.clone()) else {
            return Task::none();
        };
        if self.ui.config.downloads.offline_mode || self.sound_repairs >= tries {
            return self.leave_out(&reason);
        }

        let look = self.look_for_youtube();
        self.sound_repairs += 1;
        self.looking_up = true;
        self.ui.player.state = if self.pending_stream_autoplay {
            PlaybackState::Loading
        } else {
            PlaybackState::Paused
        };
        let generation = self.playback_gen;
        let client = self.services.client.clone();
        let cache = self.services.stream_cache.clone();
        let looking = Task::perform(
            async move {
                cache.invalidate(&video_id).await;
                services::wait_for_youtube(&client).await
            },
            move |is_there| AppMessage::YouTubeAnswered {
                generation,
                is_there,
            },
        );
        Task::batch([look, looking, self.push_integration_snapshot()])
    }

    /// Finds the sound of the song anew and goes on where it was.
    pub(super) fn reload_player(&mut self) -> Task<AppMessage> {
        if self.ui.player.track.is_none() {
            self.push_info_toast("Nothing is playing");
            return Task::none();
        }
        if self.ui.player.is_local {
            return self.seek_to(self.ui.player.position_secs);
        }
        self.sound_repairs = 0;
        self.sound_trouble("It is to be loaded again".to_owned())
    }

    /// Says so above the page if there is no connection, and goes on once there is one.
    pub(super) fn look_for_youtube(&mut self) -> Task<AppMessage> {
        if self.looks_for_youtube || self.ui.config.downloads.offline_mode {
            return Task::none();
        }
        self.looks_for_youtube = true;
        let client = self.services.client.clone();
        Task::perform(
            async move { services::can_reach_youtube(&client).await },
            AppMessage::Connection,
        )
    }

    pub(super) fn connection_seen(&mut self, is_there: bool) -> Task<AppMessage> {
        let was_cut_off = std::mem::replace(&mut self.ui.is_cut_off, !is_there);
        self.looks_for_youtube = !is_there;
        if !is_there {
            let client = self.services.client.clone();
            return Task::perform(
                async move { services::wait_for_youtube(&client).await },
                AppMessage::Connection,
            );
        }
        if !was_cut_off {
            return Task::none();
        }
        let page = if self.ui.page_error.is_some() {
            self.refresh_current_route(true)
        } else {
            Task::none()
        };
        let has_library = !self.ui.sidebar_library.active_items().is_empty();
        if has_library || !self.ui.account.signed_in {
            return page;
        }
        Task::batch([page, self.fetch_all_sidebar_library()])
    }

    pub(super) fn youtube_answered(&mut self, generation: u64, is_there: bool) -> Task<AppMessage> {
        if generation != self.playback_gen {
            return Task::none();
        }
        if is_there {
            return self.find_sound();
        }
        self.looking_up = false;
        self.ui.player.state = PlaybackState::Paused;
        self.push_error_toast("YouTube cannot be reached. Press play to try again.");
        self.push_integration_snapshot()
    }

    fn leave_out(&mut self, reason: &str) -> Task<AppMessage> {
        let reason = in_short(reason);
        self.looking_up = false;
        self.unplayable += 1;
        let track = self.ui.player.track.as_ref();
        let title = track.map(|track| track.title.clone()).unwrap_or_default();
        self.ui.player.state = PlaybackState::Stopped;

        let goes_on = self.pending_stream_autoplay && self.queue.repeat != RepeatMode::One;
        let next = if !goes_on {
            None
        } else if self.ui.config.downloads.offline_mode {
            let from = self.queue.current_index.map_or(0, |current| current + 1);
            let is_here = |item: &QueueItem| {
                let downloads = &self.services.downloads;
                downloads.resolve_local_file(&item.track.id).is_some()
            };
            let place = (from..self.queue.len()).find(|at| is_here(&self.queue.items[*at]));
            place.map(|place| {
                self.queue.current_index = Some(place);
                self.queue.items[place].clone()
            })
        } else if self.unplayable <= MOST_UNPLAYABLE {
            self.queue.step_next().cloned()
        } else {
            None
        };
        let Some(next) = next else {
            self.push_error_toast(format!("{title} cannot be played. {reason}"));
            return self.push_integration_snapshot();
        };
        self.push_error_toast(format!("Skipped {title}. {reason}"));
        self.play_queued(next)
    }
}

/// What helpers say about an error can be long. The end of it is what counts.
fn in_short(reason: &str) -> String {
    let reason = reason.trim();
    if reason.contains("Sign in to confirm") || reason.contains("not a bot") {
        return "YouTube wants you to sign in for it.".to_owned();
    }
    if reason.contains("yt-dlp") || reason.chars().count() > 90 {
        return "YouTube does not give it out.".to_owned();
    }
    let mut short = reason.to_owned();
    if !short.ends_with(['.', '!', '?']) {
        short.push('.');
    }
    short
}

fn is_list(page: &Page, playlist_id: &str) -> bool {
    let Some(header) = page.header.as_ref() else {
        return false;
    };
    let of_play = || header.play.as_ref()?.playlist_id.as_deref();
    let id = header.playlist_id.as_deref().or_else(of_play);
    header.kind.is_collection()
        && !page.tracks().is_empty()
        && id.is_some_and(|id| normalize_playlist_id(id) == normalize_playlist_id(playlist_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_short() {
        assert_eq!(in_short("Video unavailable"), "Video unavailable.");
        let long = "yt-dlp failed: ERROR: [youtube] x: Sign in to confirm you’re not a bot.";
        assert_eq!(in_short(long), "YouTube wants you to sign in for it.");
        assert_eq!(in_short(&"x".repeat(200)), "YouTube does not give it out.");
    }

    #[test]
    fn a_new_queue_forgets_how_the_last_one_grew() {
        let grown = Growth {
            token: Some("next".to_owned()),
            loading: true,
            wants_next: true,
            ..Growth::of(3)
        };
        let new = Growth::of(grown.queue + 1);
        assert_eq!((new.queue, new.token, new.loading), (4, None, false));
        assert!(!new.wants_next && !new.is_closed);
    }
}

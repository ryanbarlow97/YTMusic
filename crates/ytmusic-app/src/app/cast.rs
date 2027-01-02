//! Playing on a Chromecast, or on a TV or speaker that works like one.

use super::{UNNAMED, YtMusicApp, batch_tasks};
use crate::message::AppMessage;
use crate::services;
use futures_util::{StreamExt, future, stream};
use iced::Task;
use std::time::{Duration, Instant};
use ytmusic_audio::{AudioCommand, AudioEvent, SpectrumFrame};
use ytmusic_cast::{CastEvent, Gone, Player, Search, Song};
use ytmusic_core::{CastDevice, PlaybackState, ResolvedStream, best_thumbnail, sized_thumb};

/// As large as a TV shows it.
const COVER: u32 = 544;

#[derive(Default)]
pub(super) struct Cast {
    /// Looks for devices while the list is open.
    search: Option<Search>,
    /// One that was chosen, until it takes songs. Until then the music goes on where it is. If nobody waits for
    /// it any more, it can only be stopped after that.
    pub(super) starting: Option<Player>,
    starting_id: String,
    /// What the devices were asked for with.
    starting_number: u64,
    playing_number: u64,
    /// Whether this computer was muted before.
    was_muted: bool,
    /// When a click beside the list closed it.
    pub(super) left: Option<Instant>,
}

impl YtMusicApp {
    pub(super) fn use_other_devices(&mut self, on: bool) -> Task<AppMessage> {
        self.ui.config.integrations.other_devices = on;
        self.persist_config();
        if on { Task::none() } else { self.play_on(None) }
    }

    pub(super) fn toggle_devices(&mut self) -> Task<AppMessage> {
        // The button was pressed to close it
        let left = self.cast.left.take();
        let has_just_left = left.is_some_and(|at| at.elapsed() < Duration::from_millis(400));
        if self.ui.cast.open || has_just_left {
            self.close_devices();
            return Task::none();
        }
        self.ui.cast.open = true;
        self.ui.cast.is_cut_off = false;
        if self.ui.cast.devices.is_empty() {
            let last = self.ui.config.integrations.last_device.clone();
            self.ui.cast.devices.extend(last);
        }
        match Search::start() {
            Ok((search, found)) => {
                self.cast.search = Some(search);
                let found = stream::unfold(found, |mut found| async {
                    Some((found.recv().await?, found))
                });
                Task::run(found, AppMessage::DeviceFound)
            }
            Err(why) => {
                tracing::warn!("no devices can be looked for: {why}");
                self.ui.cast.is_cut_off = true;
                Task::none()
            }
        }
    }

    pub(super) fn close_devices(&mut self) {
        self.ui.cast.open = false;
        self.cast.search = None;
    }

    /// New ones go to the end, so that none moves under the pointer.
    pub(super) fn device_found(&mut self, device: CastDevice) {
        let known = &mut self.ui.cast.devices;
        match known.iter_mut().find(|known| known.id == device.id) {
            Some(known) => *known = device,
            None => known.push(device),
        }
    }

    /// Without one, the music comes back to this computer.
    pub(super) fn play_on(&mut self, id: Option<&str>) -> Task<AppMessage> {
        self.close_devices();
        self.ui.cast.starting = None;
        let on = self.ui.cast.on.as_ref();
        let Some(id) = id else {
            let goes_on = self.ui.is_playing();
            return match on {
                Some(_) => self.come_back(goes_on),
                None => Task::none(),
            };
        };
        if on.is_some_and(|on| on.id == id) {
            return Task::none();
        }
        if self.ui.config.downloads.offline_mode {
            self.push_info_toast("Turn offline mode off to play on other devices.");
            return Task::none();
        }
        let mut devices = self.ui.cast.devices.iter();
        let Some(device) = devices.find(|device| device.id == id).cloned() else {
            return Task::none();
        };
        if self.cast.starting.is_some() && self.cast.starting_id == id {
            self.ui.cast.starting = Some(device);
            return Task::none();
        }
        let number = self.new_number();
        let (player, events) = Player::start(device.clone());
        self.cast.starting = Some(player);
        self.cast.starting_id.clone_from(&device.id);
        self.cast.starting_number = number;
        self.ui.cast.starting = Some(device);
        self.ui.cast.has_to_allow = false;
        let events = stream::unfold(events, |mut events| async {
            Some((events.recv().await?, events))
        });
        let events = events.filter(|event| {
            future::ready(match event {
                CastEvent::Sound(event) => services::matters(event),
                _ => true,
            })
        });
        Task::run(events, move |event| AppMessage::Cast(number, event))
    }

    pub(super) fn device_says(&mut self, number: u64, event: CastEvent) -> Task<AppMessage> {
        if self.cast.starting.is_some() && number == self.cast.starting_number {
            match event {
                CastEvent::HasToAllow => self.ui.cast.has_to_allow = true,
                CastEvent::Ready if self.ui.cast.starting.is_some() => return self.go_there(),
                CastEvent::Ready => self.cast.starting = None,
                CastEvent::Gone(why) => {
                    tracing::warn!("the device does not start: {why:?}");
                    self.cast.starting = None;
                    if let Some(device) = self.ui.cast.starting.take() {
                        self.push_error_toast(format!("Couldn’t play on {}.", device.name));
                    }
                }
                CastEvent::Sound(_) | CastEvent::Volume { .. } => {}
            }
            return Task::none();
        }
        if !self.ui.is_away() || number != self.cast.playing_number {
            return Task::none();
        }
        match event {
            CastEvent::Sound(event) => {
                // The device has let go of it, so to hear it again it has to be loaded again
                if matches!(event, AudioEvent::TrackEnded { generation, .. } if generation == self.playback_gen)
                {
                    self.sound_found = false;
                }
                self.handle_audio_event(event)
            }
            CastEvent::Volume { level, muted } => {
                self.ui.player.volume = level;
                self.ui.player.muted = muted;
                self.push_integration_snapshot()
            }
            CastEvent::Gone(why) => {
                let name = self.ui.cast.on.as_ref().map(|on| on.name.as_str());
                let name = name.unwrap_or_default();
                let mut words = match why {
                    Gone::Lost => format!("{name} can’t be reached any more."),
                    Gone::Taken | Gone::NoAnswer(_) => format!("{name} stopped."),
                };
                if self.has_song_on() {
                    words.push_str(" Press play to go on here.");
                }
                self.push_info_toast(words);
                self.come_back_paused()
            }
            CastEvent::HasToAllow | CastEvent::Ready => Task::none(),
        }
    }

    /// The device that was chosen takes songs now.
    fn go_there(&mut self) -> Task<AppMessage> {
        let goes_on = self.ui.is_playing();
        if !self.ui.is_away() {
            self.cast.was_muted = self.ui.player.muted;
        }
        drop(self.services.audio.play_on(self.cast.starting.take()));
        self.cast.playing_number = self.cast.starting_number;
        self.ui.cast.on = self.ui.cast.starting.take();
        self.ui.config.integrations.last_device = self.ui.cast.on.clone();
        self.persist_config();
        self.move_song(goes_on)
    }

    fn come_back(&mut self, goes_on: bool) -> Task<AppMessage> {
        drop(self.services.audio.play_on(None));
        self.ui.cast.on = None;
        let volume = self.ui.config.window.last_volume.clamp(0.0, 1.0);
        self.ui.player.volume = volume;
        self.ui.player.muted = self.cast.was_muted;
        let audio = &self.services.audio;
        audio.send(AudioCommand::SetVolume(volume));
        audio.send(AudioCommand::SetMuted(self.cast.was_muted));
        self.move_song(goes_on)
    }

    /// Nobody expects this computer to start by itself.
    fn come_back_paused(&mut self) -> Task<AppMessage> {
        self.growth.wants_next = false;
        self.come_back(false)
    }

    /// Other devices have no way to the downloads.
    pub(super) fn leave_devices(&mut self) -> Task<AppMessage> {
        self.ui.cast.starting = None;
        if self.ui.is_away() {
            self.come_back_paused()
        } else {
            Task::none()
        }
    }

    fn has_song_on(&self) -> bool {
        self.ui.player.track.is_some() && self.ui.player.state != PlaybackState::Stopped
    }

    /// The song goes on from its place where the music plays now.
    fn move_song(&mut self, goes_on: bool) -> Task<AppMessage> {
        self.ab_loop.clear();
        self.sync_ab_loop();
        self.forget_next();
        self.last_play_tick = None;
        self.ui.video = None;
        self.ui.spectrum = SpectrumFrame::default();
        self.sync_audio_spectrum_and_video();
        let mut tasks = Vec::new();
        let is_coming = self.looking_up || self.pending_playlist_start.is_some();
        let has_song_on = self.has_song_on();
        if is_coming || has_song_on {
            self.pending_stream_autoplay = goes_on;
            self.ui.player.state = if goes_on {
                PlaybackState::Loading
            } else {
                PlaybackState::Paused
            };
        }
        // One that is being looked up finds its way by itself
        if has_song_on && !is_coming {
            let player = &self.ui.player;
            let is_live = player.track.as_ref().is_some_and(|track| track.is_live);
            self.pending_stream_start_secs = if is_live { 0.0 } else { player.position_secs };
            self.sound_found = false;
            self.sound_repairs = 0;
            tasks.push(self.find_sound());
        }
        tasks.push(self.push_integration_snapshot());
        batch_tasks(tasks)
    }

    /// A device shows what it is told along with the song, and nobody knows the name of one from a link yet.
    pub(super) fn waits_for_name(&self) -> bool {
        let track = self.ui.player.track.as_ref();
        self.growth.asked && track.is_some_and(|track| track.title == UNNAMED)
    }

    /// Hands a song to the device.
    pub(super) fn load_there(
        &mut self,
        video_id: &str,
        stream: Option<ResolvedStream>,
    ) -> Task<AppMessage> {
        let Some(stream) = stream else {
            // It was looked up before the device was there
            return self.find_sound();
        };
        // YouTube lets no other page read the lists that they come in
        if stream.is_live || stream.mime_type.contains("mpegurl") {
            return self.stay_silent("Live stations only play on this computer.");
        }
        self.fit_skips();
        let start_secs = std::mem::take(&mut self.pending_stream_start_secs);
        let start_secs = self.skips.start_at(start_secs);
        let Some(track) = self.ui.player.track.as_ref() else {
            return Task::none();
        };
        let artists: Vec<&str> = track.artists.iter().map(|one| one.text.as_str()).collect();
        let cover = best_thumbnail(&track.thumbnails, COVER);
        let cover = cover.filter(|url| url.starts_with("http"));
        self.services.audio.load_there(Song {
            generation: self.playback_gen,
            video_id: video_id.to_owned(),
            url: stream.audio_url.clone(),
            mime: stream.mime_type.clone(),
            title: track.title.clone(),
            artist: if artists.is_empty() {
                track.author.clone()
            } else {
                artists.join(", ")
            },
            album: track.album.as_ref().map(|album| album.text.clone()),
            cover: cover.map(|url| sized_thumb(url, COVER)),
            autoplay: self.pending_stream_autoplay,
            start_secs,
        });
        self.show_source(video_id, false, Some(stream));
        self.sound_opened = false;
        self.ended_early = false;
        self.next_up = None;
        self.push_integration_snapshot()
    }

    fn stay_silent(&mut self, why: &str) -> Task<AppMessage> {
        self.looking_up = false;
        self.pending_stream_autoplay = false;
        self.ui.player.state = PlaybackState::Paused;
        self.push_info_toast(why);
        self.push_integration_snapshot()
    }
}

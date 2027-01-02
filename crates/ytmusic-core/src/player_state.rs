use crate::types::{
    BrowseTarget, Endpoint, Item, ItemKind, LikeStatus, PlayRecord, QueueItem, RepeatMode, Track,
    VideoType, WatchEndpoint,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use url::Url;

/// Default window during which optimistic track/playlist transitions reject stale snapshots.
pub const DEFAULT_SETTLE_TIMEOUT: Duration = Duration::from_secs(8);

/// Minimum guard window after an A-B loop seek to suppress duplicate jump triggers.
pub const AB_LOOP_SEEK_GUARD: Duration = Duration::from_millis(500);

/// No loop is shorter, in seconds.
const LEAST_LOOP: f64 = 0.5;

/// Final countdown window (in seconds) during which [`SleepTimer`] smoothly fades playback volume.
pub const FADE_WINDOW_SECS: f64 = 20.0;

/// Duration threshold (in seconds) used by the single-channel podcast heuristic.
const PODCAST_HEURISTIC_SECS: u32 = 20 * 60;

/// Position threshold (in seconds) beyond which pressing Previous restarts the current track.
const PREV_RESTART_THRESHOLD_SECS: f64 = 3.0;

/// Normalizes a playlist identifier by stripping an optional `"VL"` browse prefix.
pub fn normalize_playlist_id(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

fn normalize_optional_playlist_id(playlist_id: Option<String>) -> Option<String> {
    playlist_id.and_then(|raw| {
        let bare = normalize_playlist_id(raw.trim());
        if bare.is_empty() {
            None
        } else {
            Some(bare.to_string())
        }
    })
}

// ---------------------------------------------------------------------------
// Settler — Optimistic Track & Playlist Switching Gate
// ---------------------------------------------------------------------------

/// Guards player state updates during asynchronous track and playlist transitions.
///
/// When the user selects a new track or collection, playback backends may continue emitting
/// snapshots for the previous track or transient empty states before the new stream lands.
/// `Settler` rejects those stale updates until either the expected target arrives or the
/// timeout elapses.
#[derive(Debug, Clone)]
pub struct Settler {
    pub expected_video_id: Option<String>,
    pub expected_playlist_id: Option<String>,
    pub generation: u64,
    pub started_at: Option<Instant>,
    pub timeout: Duration,
}

impl Default for Settler {
    fn default() -> Self {
        Self::new()
    }
}

impl Settler {
    /// Creates an idle settler using [`DEFAULT_SETTLE_TIMEOUT`] (8 seconds).
    pub fn new() -> Self {
        Self::with_timeout(DEFAULT_SETTLE_TIMEOUT)
    }

    /// Creates an idle settler with a custom expiration timeout.
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            expected_video_id: None,
            expected_playlist_id: None,
            generation: 0,
            started_at: None,
            timeout,
        }
    }

    /// Registers an optimistic transition to `video_id` (and optional `playlist_id`), returning the
    /// new monotonically increasing generation token.
    pub fn expect_track(
        &mut self,
        video_id: impl Into<String>,
        playlist_id: Option<String>,
    ) -> u64 {
        self.expect_track_at(video_id, playlist_id, Instant::now())
    }

    /// Deterministic timestamp variant of [`Self::expect_track`].
    pub fn expect_track_at(
        &mut self,
        video_id: impl Into<String>,
        playlist_id: Option<String>,
        now: Instant,
    ) -> u64 {
        let video_id = video_id.into();
        self.generation = self.generation.wrapping_add(1);
        self.expected_video_id = (!video_id.is_empty()).then_some(video_id);
        self.expected_playlist_id = normalize_optional_playlist_id(playlist_id);
        self.started_at = if self.expected_video_id.is_some() || self.expected_playlist_id.is_some()
        {
            Some(now)
        } else {
            None
        };
        self.generation
    }

    /// Registers an optimistic transition to `playlist_id` when the opening track is not yet known,
    /// returning the new monotonically increasing generation token.
    pub fn expect_playlist(&mut self, playlist_id: impl Into<String>) -> u64 {
        self.expect_playlist_at(playlist_id, Instant::now())
    }

    /// Deterministic timestamp variant of [`Self::expect_playlist`].
    pub fn expect_playlist_at(&mut self, playlist_id: impl Into<String>, now: Instant) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.expected_video_id = None;
        self.expected_playlist_id = normalize_optional_playlist_id(Some(playlist_id.into()));
        self.started_at = self.expected_playlist_id.is_some().then_some(now);
        self.generation
    }

    /// Returns `true` if the settler is actively waiting for a target at `now`.
    pub fn is_pending(&self, now: Instant) -> bool {
        let has_target = self.expected_video_id.is_some() || self.expected_playlist_id.is_some();
        if !has_target {
            return false;
        }
        match self.started_at {
            Some(started) => now.saturating_duration_since(started) < self.timeout,
            None => false,
        }
    }

    /// Evaluates whether an incoming player snapshot should be accepted at `now`.
    ///
    /// Automatically clears the pending expectation once the expected target arrives or once the
    /// timeout expires so subsequent updates flow through normally.
    pub fn accepts(
        &mut self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
        now: Instant,
    ) -> bool {
        if !self.is_pending(now) {
            if self.expected_video_id.is_some() || self.expected_playlist_id.is_some() {
                self.clear();
            }
            return true;
        }

        let video_matches = match self.expected_video_id.as_deref() {
            Some(expected) => video_id == Some(expected),
            None => true,
        };
        let playlist_matches = match self.expected_playlist_id.as_deref() {
            Some(expected) => playlist_id.map(normalize_playlist_id) == Some(expected),
            None => true,
        };

        if video_matches && playlist_matches {
            self.clear();
            true
        } else {
            false
        }
    }

    /// Clears any pending track or playlist expectation while preserving [`Self::generation`].
    pub fn clear(&mut self) {
        self.expected_video_id = None;
        self.expected_playlist_id = None;
        self.started_at = None;
    }
}

fn playable_video_id(item: &Item) -> Option<&str> {
    if item.unavailable || !item.kind.is_playable_track() {
        return None;
    }
    item.video_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            item.play
                .as_ref()
                .and_then(|ep| ep.video_id.as_deref())
                .filter(|id| !id.is_empty())
        })
}

// ---------------------------------------------------------------------------
// QueueManager — Playback Queue, Shuffle, Repeat & Track Manipulation
// ---------------------------------------------------------------------------

/// Action returned by [`QueueManager::step_prev`] to instruct the player how to handle Previous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrevAction {
    /// Restart the currently playing track from position `0:00`.
    RestartCurrent,
    /// Switch playback to the queue item at the returned index.
    SwitchTo(usize),
    /// No track is available to restart or switch to.
    None,
}

/// Manages the active playback queue, shuffle state, repeat mode, and queue mutations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueManager {
    pub items: Vec<QueueItem>,
    pub current_index: Option<usize>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub unshuffled: Option<Vec<QueueItem>>,
    pub playlist_id: Option<String>,
}

impl QueueManager {
    /// Creates an empty queue manager.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of items in the queue.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` when the queue contains no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Replaces the entire queue and clears any prior shuffle snapshot cleanly.
    pub fn set_queue(
        &mut self,
        items: Vec<QueueItem>,
        current_index: Option<usize>,
        playlist_id: Option<String>,
    ) {
        self.current_index = current_index.filter(|&idx| idx < items.len());
        self.items = items;
        self.playlist_id = playlist_id;
        self.shuffle = false;
        self.unshuffled = None;
    }

    /// Returns a shared reference to the currently selected queue item.
    pub fn current(&self) -> Option<&QueueItem> {
        self.current_index.and_then(|idx| self.items.get(idx))
    }

    /// Returns a mutable reference to the currently selected queue item.
    pub fn current_mut(&mut self) -> Option<&mut QueueItem> {
        self.current_index.and_then(|idx| self.items.get_mut(idx))
    }

    /// Peeks the item that auto-advance will play next under the active [`RepeatMode`].
    pub fn next_item(&self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            return None;
        }
        let Some(idx) = self.current_index else {
            return self.items.first();
        };
        if idx >= self.items.len() {
            return None;
        }
        match self.repeat {
            RepeatMode::One => self.items.get(idx),
            RepeatMode::All => self.items.get((idx + 1) % self.items.len()),
            RepeatMode::None => self.items.get(idx + 1),
        }
    }

    /// Whether the song may fade into the one that auto-advance will play next. Songs that follow one another
    /// on an album are left as they were made, and nobody wants to miss the end of an episode.
    pub fn may_fade(&self) -> bool {
        let (Some(now), Some(next)) = (self.current(), self.next_item()) else {
            return false;
        };
        let (now, next) = (&now.track, &next.track);
        let on_album = !self.shuffle && now.id != next.id && self.is_same_album(now, next);
        !on_album && !is_podcast_track(now) && !is_podcast_track(next)
    }

    /// Songs of the page of an album do not name it. They are played from its list, which may only be known
    /// of the queue.
    fn is_same_album(&self, a: &Track, b: &Track) -> bool {
        fn page(track: &Track) -> Option<&str> {
            let browse = track.album.as_ref()?.browse.as_ref()?;
            Some(&browse.id)
        }
        let list = |track: &Track| {
            track
                .playlist_id
                .as_ref()
                .or(self.playlist_id.as_ref())
                .cloned()
        };
        match (page(a), page(b)) {
            (Some(a), Some(b)) => a == b,
            _ => list(a).is_some_and(|of_a| is_album_list(&of_a) && list(b) == Some(of_a)),
        }
    }

    /// Advances the queue for automatic track completion, honoring [`RepeatMode`].
    ///
    /// Returns `None` when reaching the end of the queue under [`RepeatMode::None`].
    pub fn advance(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            self.current_index = None;
            return None;
        }
        let Some(idx) = self.current_index else {
            self.current_index = Some(0);
            return self.items.first();
        };
        if idx >= self.items.len() {
            self.current_index = None;
            return None;
        }
        match self.repeat {
            RepeatMode::One => self.items.get(idx),
            RepeatMode::All => {
                let next = (idx + 1) % self.items.len();
                self.current_index = Some(next);
                self.items.get(next)
            }
            RepeatMode::None => {
                let next = idx + 1;
                if next < self.items.len() {
                    self.current_index = Some(next);
                    self.items.get(next)
                } else {
                    None
                }
            }
        }
    }

    /// Handles an explicit Next-track action.
    ///
    /// Advances past the current track even under [`RepeatMode::One`], and wraps to index `0`
    /// under [`RepeatMode::All`].
    pub fn step_next(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            self.current_index = None;
            return None;
        }
        let Some(idx) = self.current_index else {
            self.current_index = Some(0);
            return self.items.first();
        };
        if idx >= self.items.len() {
            self.current_index = None;
            return None;
        }
        match self.repeat {
            RepeatMode::All => {
                let next = (idx + 1) % self.items.len();
                self.current_index = Some(next);
                self.items.get(next)
            }
            RepeatMode::None | RepeatMode::One => {
                let next = idx + 1;
                if next < self.items.len() {
                    self.current_index = Some(next);
                    self.items.get(next)
                } else {
                    None
                }
            }
        }
    }

    /// Handles an explicit Previous-track action given the current playback position in seconds.
    ///
    /// If `position_secs > 3.0`, returns [`PrevAction::RestartCurrent`] without changing
    /// [`Self::current_index`]. Otherwise moves to the previous track (wrapping to the tail under
    /// [`RepeatMode::All`]) or restarts index `0`.
    pub fn step_prev(&mut self, position_secs: f64) -> PrevAction {
        let Some(idx) = self.current_index else {
            return PrevAction::None;
        };
        if idx >= self.items.len() {
            return PrevAction::None;
        }
        if position_secs.is_finite() && position_secs > PREV_RESTART_THRESHOLD_SECS {
            return PrevAction::RestartCurrent;
        }
        if idx > 0 {
            let prev = idx - 1;
            self.current_index = Some(prev);
            return PrevAction::SwitchTo(prev);
        }
        if self.repeat == RepeatMode::All && self.items.len() > 1 {
            let last = self.items.len() - 1;
            self.current_index = Some(last);
            return PrevAction::SwitchTo(last);
        }
        PrevAction::RestartCurrent
    }

    /// Toggles shuffle on or off using a deterministic Fisher-Yates shuffle seeded by `seed`.
    ///
    /// - Turning shuffle **on** saves the original order in [`Self::unshuffled`], anchors the
    ///   currently playing track at index `0`, and shuffles the remaining items.
    /// - Turning shuffle **off** restores [`Self::unshuffled`] and repositions
    ///   [`Self::current_index`] to point at the currently playing track.
    pub fn toggle_shuffle(&mut self, seed: u64) {
        if !self.shuffle {
            self.shuffle = true;
            self.unshuffled = Some(self.items.clone());
            if self.items.len() <= 1 {
                return;
            }
            if let Some(cur) = self.current_index.filter(|&i| i < self.items.len()) {
                let current = self.items.remove(cur);
                self.items.insert(0, current);
                self.current_index = Some(0);
                fisher_yates_shuffle(&mut self.items[1..], seed);
            } else {
                fisher_yates_shuffle(&mut self.items, seed);
            }
        } else {
            self.shuffle = false;
            let active_key = self
                .current()
                .map(|item| (item.track.id.clone(), item.set_video_id.clone()));

            if let Some(original) = self.unshuffled.take() {
                let restored_index = active_key.and_then(|(track_id, set_video_id)| {
                    find_queue_item_index(&original, &track_id, set_video_id.as_deref())
                });
                self.items = original;
                self.current_index = match restored_index {
                    Some(idx) => Some(idx),
                    None if self.current_index.is_some() && !self.items.is_empty() => Some(0),
                    None => None,
                };
            }
        }
    }

    /// Cycles [`Self::repeat`] (`None -> All -> One -> None`) and returns the new mode.
    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.repeat = self.repeat.next();
        self.repeat
    }

    /// Inserts `item` immediately after [`Self::current_index`] without interrupting the current
    /// track.
    pub fn play_next(&mut self, item: QueueItem) {
        let active_key = self
            .current()
            .map(|cur| (cur.track.id.clone(), cur.set_video_id.clone()));

        let insert_at = match self.current_index {
            Some(cur) => (cur + 1).min(self.items.len()),
            None => 0,
        };
        self.items.insert(insert_at, item.clone());

        if let Some(orig) = self.unshuffled.as_mut() {
            let orig_insert = active_key
                .and_then(|(id, set_id)| find_queue_item_index(orig, &id, set_id.as_deref()))
                .map_or(0, |idx| (idx + 1).min(orig.len()));
            orig.insert(orig_insert, item);
        }
    }

    /// Appends `item` to the manual portion of the queue (right before upcoming automix items, or
    /// at the end if none exist) without hijacking the currently playing track.
    pub fn add_to_queue(&mut self, item: QueueItem) {
        let active_key = self
            .current()
            .map(|cur| (cur.track.id.clone(), cur.set_video_id.clone()));

        let search_from = self
            .current_index
            .map_or(0, |cur| (cur + 1).min(self.items.len()));
        let insert_at = self.items[search_from..]
            .iter()
            .position(|entry| entry.is_automix)
            .map_or(self.items.len(), |offset| search_from + offset);
        self.items.insert(insert_at, item.clone());

        if let Some(orig) = self.unshuffled.as_mut() {
            let orig_from = active_key
                .and_then(|(id, set_id)| find_queue_item_index(orig, &id, set_id.as_deref()))
                .map_or(0, |idx| (idx + 1).min(orig.len()));
            let orig_insert = orig[orig_from..]
                .iter()
                .position(|entry| entry.is_automix)
                .map_or(orig.len(), |offset| orig_from + offset);
            orig.insert(orig_insert, item);
        }
    }

    /// Where the songs end that are still to come and were not suggested.
    pub fn own_end(&self) -> usize {
        let next = self.current_index.map_or(0, |current| current + 1);
        let own = self.items.iter().skip(next);
        next + own.take_while(|item| !item.is_automix).count()
    }

    /// Puts `item` before the one at `at`, after which it comes even without shuffle.
    pub fn insert(&mut self, item: QueueItem, at: usize) {
        let at = at.min(self.items.len());
        if let Some(orig) = self.unshuffled.as_mut() {
            let after = at.checked_sub(1).map(|before| &self.items[before]);
            let place = after
                .and_then(|before| {
                    find_queue_item_index(orig, &before.track.id, before.set_video_id.as_deref())
                })
                .map_or(0, |before| before + 1);
            orig.insert(place, item.clone());
        }
        self.items.insert(at, item);
        if let Some(current) = self.current_index.as_mut()
            && at <= *current
        {
            *current += 1;
        }
    }

    /// Moves the item at `from` before the one that is at `at` now. A suggested one becomes part of the
    /// queue. Returns whether anything has changed.
    pub fn move_before(&mut self, from: usize, at: usize) -> bool {
        let Some(item) = self.items.get_mut(from) else {
            return false;
        };
        let was_suggested = std::mem::take(&mut item.is_automix);
        let to = if at > from { at - 1 } else { at };
        let has_moved = to != from && self.move_item(from, to);
        has_moved || was_suggested
    }

    /// Moves the item at `from` to `to`, keeping [`Self::current_index`] anchored to the same
    /// playing track. Returns `false` if either index is out of bounds.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() {
            return false;
        }
        if from == to {
            return true;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);

        if let Some(cur) = self.current_index {
            self.current_index = Some(if cur == from {
                to
            } else if from < cur && cur <= to {
                cur - 1
            } else if to <= cur && cur < from {
                cur + 1
            } else {
                cur
            });
        }
        true
    }

    /// Removes and returns the item at `index`, keeping [`Self::current_index`] valid and aligned.
    pub fn remove_item(&mut self, index: usize) -> Option<QueueItem> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);

        if let Some(orig) = self.unshuffled.as_mut()
            && let Some(orig_idx) =
                find_queue_item_index(orig, &removed.track.id, removed.set_video_id.as_deref())
        {
            orig.remove(orig_idx);
        }

        if let Some(cur) = self.current_index {
            self.current_index = if self.items.is_empty() {
                None
            } else if index < cur {
                Some(cur - 1)
            } else if index == cur {
                Some(cur.min(self.items.len() - 1))
            } else {
                Some(cur)
            };
        }

        Some(removed)
    }

    /// Adds what comes to a list that is played already. With shuffle on, songs are mixed among those that are
    /// still to come. Suggested ones go to the end as they are.
    pub fn extend(&mut self, items: Vec<QueueItem>, seed: u64) {
        let mut state = seed;
        for item in items {
            let end = if item.is_automix {
                self.items.len()
            } else {
                self.own_end()
            };
            if let Some(orig) = self.unshuffled.as_mut() {
                let own = |entry: &QueueItem| !entry.is_automix;
                let place = if item.is_automix {
                    orig.len()
                } else {
                    orig.iter().rposition(own).map_or(0, |last| last + 1)
                };
                orig.insert(place, item.clone());
            }
            let first = self.current_index.map_or(0, |current| current + 1);
            let place = if self.shuffle && !item.is_automix && end > first {
                first + (splitmix64_next(&mut state) % (end - first + 1) as u64) as usize
            } else {
                end
            };
            self.items.insert(place, item);
        }
    }

    /// Takes out the songs that are still to come and were not suggested. Returns how many there were.
    pub fn clear_upcoming(&mut self) -> usize {
        let next = self.current_index.map_or(0, |current| current + 1);
        let end = self.own_end();
        for index in (next..end).rev() {
            self.remove_item(index);
        }
        end - next
    }

    /// Converts a catalog [`Item`] into a playable [`Track`] when it represents an available track.
    pub fn track_from_item(item: &Item) -> Option<Track> {
        let video_id = playable_video_id(item)?;
        let author = item
            .artists
            .iter()
            .map(|link| link.text.trim())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let channel_id = item
            .artists
            .iter()
            .filter_map(|link| link.browse.as_ref())
            .map(|browse| browse.id.as_str())
            .find(|id| id.starts_with("UC"))
            .map(str::to_string);
        let is_live = item
            .duration
            .as_deref()
            .is_some_and(|d| d.trim().eq_ignore_ascii_case("LIVE"));
        let duration_seconds = if is_live {
            0
        } else {
            item.duration
                .as_deref()
                .map(parse_duration_str)
                .unwrap_or(0)
        };
        let video_type = match item.kind {
            ItemKind::Song => VideoType::MusicAudio,
            ItemKind::Video => VideoType::MusicVideo,
            ItemKind::Episode => VideoType::PodcastEpisode,
            _ => VideoType::Unknown,
        };
        let playlist_id = item
            .playlist_id
            .clone()
            .or_else(|| item.play.as_ref().and_then(|ep| ep.playlist_id.clone()));

        Some(Track {
            id: video_id.to_string(),
            title: item.title.clone(),
            author,
            artists: item.artists.clone(),
            album: item.album.clone(),
            channel_id,
            duration_seconds,
            thumbnails: item.thumbs.clone(),
            like_status: item.like_status.unwrap_or(LikeStatus::Unknown),
            video_type,
            is_live,
            local_path: None,
            local_cover_path: None,
            playlist_id,
        })
    }

    /// Convenience helper converting an available playable [`Item`] into a [`QueueItem`].
    pub fn queue_item_from_item(item: &Item) -> Option<QueueItem> {
        let track = Self::track_from_item(item)?;
        Some(QueueItem {
            track,
            set_video_id: item.set_video_id.clone(),
            counterpart_id: None,
            is_automix: false,
        })
    }
}

/// Top-level alias for [`QueueManager::track_from_item`].
pub fn track_from_item(item: &Item) -> Option<Track> {
    QueueManager::track_from_item(item)
}

fn find_queue_item_index(
    items: &[QueueItem],
    track_id: &str,
    set_video_id: Option<&str>,
) -> Option<usize> {
    if let Some(set_id) = set_video_id
        && let Some(pos) = items.iter().position(|item| {
            item.track.id == track_id && item.set_video_id.as_deref() == Some(set_id)
        })
    {
        return Some(pos);
    }
    items.iter().position(|item| item.track.id == track_id)
}

fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn fisher_yates_shuffle<T>(slice: &mut [T], seed: u64) {
    if slice.len() <= 1 {
        return;
    }
    let mut state = seed;
    for i in (1..slice.len()).rev() {
        let j = (splitmix64_next(&mut state) % (i as u64 + 1)) as usize;
        slice.swap(i, j);
    }
}

// ---------------------------------------------------------------------------
// AbLoop — Section Loop with Seek Guard
// ---------------------------------------------------------------------------

/// Tracks an A-B playback loop range with a seek cooldown to prevent duplicate loop seeks while
/// an audio seek is still settling.
#[derive(Debug, Clone, Default)]
pub struct AbLoop {
    pub a: Option<f64>,
    pub b: Option<f64>,
    pub guard_until: Option<Instant>,
}

impl AbLoop {
    /// Creates an inactive A-B loop state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the loop start point `A` in seconds, clearing `B` if it would no longer follow `A`.
    pub fn set_a(&mut self, pos: f64) {
        if !pos.is_finite() {
            return;
        }
        let pos = pos.max(0.0);
        self.a = Some(pos);
        if let Some(b) = self.b
            && b <= pos + LEAST_LOOP
        {
            self.b = None;
        }
    }

    /// Sets the end of the loop, from the start of the song if there is no other. Says whether it is far
    /// enough after the start.
    pub fn set_b(&mut self, pos: f64, now: Instant) -> bool {
        let start = self.a.unwrap_or(0.0);
        if !pos.is_finite() || pos <= start + LEAST_LOOP {
            return false;
        }
        self.a = Some(start);
        self.b = Some(pos);
        self.guard_until = Some(now + AB_LOOP_SEEK_GUARD);
        true
    }

    /// Records a manual or programmatic seek at `now`, suppressing loop re-triggers for 500ms.
    pub fn notify_seek(&mut self, now: Instant) {
        self.guard_until = Some(now + AB_LOOP_SEEK_GUARD);
    }

    /// Clears both loop points and any active seek guard.
    pub fn clear(&mut self) {
        self.a = None;
        self.b = None;
        self.guard_until = None;
    }

    /// Returns the active `(a, b)` bounds when both markers are set and `a < b`.
    pub fn bounds(&self) -> Option<(f64, f64)> {
        match (self.a, self.b) {
            (Some(a), Some(b)) if b > a => Some((a, b)),
            _ => None,
        }
    }

    /// Returns `true` when both loop bounds are active.
    pub fn is_active(&self) -> bool {
        self.bounds().is_some()
    }

    /// Checks whether playback at `pos` should jump back to `a` at `now`.
    ///
    /// Returns `Some(a)` when `pos >= b` outside the seek guard window, and automatically arms
    /// [`Self::guard_until`] for 500ms so subsequent ticks do not issue duplicate seeks.
    pub fn should_loop(&mut self, pos: f64, now: Instant) -> Option<f64> {
        if !pos.is_finite() {
            return None;
        }
        let (a, b) = self.bounds()?;
        if let Some(until) = self.guard_until
            && now < until
        {
            return None;
        }
        if pos >= b {
            self.guard_until = Some(now + AB_LOOP_SEEK_GUARD);
            Some(a)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// SleepTimer — Countdown & End-of-Track Timer with Mute-Preserving Fade
// ---------------------------------------------------------------------------

/// Operating mode for [`SleepTimer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SleepMode {
    #[default]
    Off,
    Countdown {
        ends_at: Instant,
    },
    EndOfTrack,
}

/// Output produced by [`SleepTimer::tick`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SleepTick {
    /// No active countdown tick is running (timer is off or waiting for end of track).
    Inactive,
    /// Countdown is active with `secs` remaining and an optional faded volume target.
    Remaining { secs: f64, fade_volume: Option<f32> },
    /// Countdown has reached zero and playback should be paused.
    Expired,
}

/// Schedules automatic playback pause after a duration or at the end of the current track.
///
/// During the final [`FADE_WINDOW_SECS`] seconds of a countdown, volume is smoothly faded down
/// from the saved baseline volume while strictly preserving mute state (`fade_volume` is always
/// `None` when muted so a muted player is never accidentally unmuted).
#[derive(Debug, Clone, Default)]
pub struct SleepTimer {
    pub mode: SleepMode,
    pub saved_volume: Option<f32>,
}

impl SleepTimer {
    /// Creates a disabled sleep timer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a countdown for `minutes` minutes from `now`.
    pub fn start_minutes(&mut self, minutes: u64, now: Instant) {
        self.start_duration(Duration::from_secs(minutes.saturating_mul(60)), now);
    }

    /// Starts a countdown for `duration` from `now`.
    pub fn start_duration(&mut self, duration: Duration, now: Instant) {
        let ends_at = now.checked_add(duration).unwrap_or(now);
        self.mode = SleepMode::Countdown { ends_at };
        self.saved_volume = None;
    }

    /// Configures the timer to stop playback when the current track finishes.
    pub fn start_after_track(&mut self) {
        self.mode = SleepMode::EndOfTrack;
        self.saved_volume = None;
    }

    /// Cancels the timer and returns any saved pre-fade volume for the caller to restore.
    pub fn cancel(&mut self) -> Option<f32> {
        self.mode = SleepMode::Off;
        self.saved_volume.take()
    }

    /// Returns `true` when either a countdown or end-of-track sleep mode is active.
    pub fn is_active(&self) -> bool {
        !matches!(self.mode, SleepMode::Off)
    }

    /// Takes and clears the saved pre-fade volume after expiration or pause settlement.
    pub fn take_saved_volume(&mut self) -> Option<f32> {
        self.saved_volume.take()
    }

    /// Notifies the timer that the current track finished naturally.
    ///
    /// Returns `true` (and disables the timer) when in [`SleepMode::EndOfTrack`].
    pub fn on_track_ended(&mut self) -> bool {
        if matches!(self.mode, SleepMode::EndOfTrack) {
            self.mode = SleepMode::Off;
            true
        } else {
            false
        }
    }

    /// Advances the sleep timer at `now`.
    ///
    /// When `is_muted` is `true`, `fade_volume` is guaranteed to be `None` so muted playback is
    /// never unmuted during fade-out. When unmuted inside the final [`FADE_WINDOW_SECS`] seconds,
    /// `saved_volume` is captured once from `base_volume` and faded linearly to `0.0`.
    pub fn tick(&mut self, now: Instant, base_volume: f32, is_muted: bool) -> SleepTick {
        let SleepMode::Countdown { ends_at } = self.mode else {
            return SleepTick::Inactive;
        };

        if now >= ends_at {
            self.mode = SleepMode::Off;
            return SleepTick::Expired;
        }

        let remaining = ends_at.duration_since(now).as_secs_f64();
        if remaining > FADE_WINDOW_SECS {
            return SleepTick::Remaining {
                secs: remaining,
                fade_volume: None,
            };
        }

        if is_muted {
            return SleepTick::Remaining {
                secs: remaining,
                fade_volume: None,
            };
        }

        let baseline = if base_volume.is_finite() {
            base_volume.max(0.0)
        } else {
            0.0
        };
        let origin = *self.saved_volume.get_or_insert(baseline);
        let ratio = (remaining / FADE_WINDOW_SECS).clamp(0.0, 1.0) as f32;
        let fade_volume = (origin * ratio).max(0.0);

        SleepTick::Remaining {
            secs: remaining,
            fade_volume: Some(fade_volume),
        }
    }

    /// How many minutes are left, the last of which counts as a whole one.
    pub fn minutes_left(&self, now: Instant) -> Option<u32> {
        let SleepMode::Countdown { ends_at } = self.mode else {
            return None;
        };
        let left = ends_at.saturating_duration_since(now).as_secs_f64();
        Some((left / 60.0).ceil() as u32)
    }
}

// ---------------------------------------------------------------------------
// Formatting, Search Folding, Thumbnails, Podcasts & URL Parsing
// ---------------------------------------------------------------------------

/// Formats a playback position or duration in seconds as `m:ss` or `h:mm:ss`.
///
/// Negative, `NaN`, and infinite inputs are clamped to `"0:00"`.
pub fn clock(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0:00".to_string();
    }
    let total = secs.floor() as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let rem_secs = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{rem_secs:02}")
    } else {
        format!("{mins}:{rem_secs:02}")
    }
}

/// Formats an aggregate duration in seconds using non-breaking spaces (`\u{00A0}`).
///
/// Examples:
/// - `0` -> `"0\u{00A0}min"`
/// - `1..=29` -> `"< 1\u{00A0}min"`
/// - `60` -> `"1\u{00A0}min"`
/// - `2520` -> `"42\u{00A0}min"`
/// - `8100` -> `"2\u{00A0}h 15\u{00A0}min"`
pub fn duration_text(total_secs: u64) -> String {
    const NBSP: char = '\u{00A0}';
    if total_secs == 0 {
        return format!("0{NBSP}min");
    }
    if total_secs < 30 {
        return format!("< 1{NBSP}min");
    }
    let total_mins = total_secs.saturating_add(30) / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours == 0 {
        format!("{mins}{NBSP}min")
    } else if mins == 0 {
        format!("{hours}{NBSP}h")
    } else {
        format!("{hours}{NBSP}h {mins}{NBSP}min")
    }
}

/// Parses a colon-separated duration string (`"3:45"`, `"1:02:05"`) into total seconds.
///
/// Returns `0` for empty, non-colon, or malformed inputs.
pub fn parse_duration_str(s: &str) -> u32 {
    let trimmed = s.trim();
    if !trimmed.contains(':') {
        return 0;
    }
    let mut total: u32 = 0;
    for part in trimmed.split(':') {
        if part.is_empty() {
            return 0;
        }
        let Ok(value) = part.parse::<u32>() else {
            return 0;
        };
        total = total.saturating_mul(60).saturating_add(value);
    }
    total
}

/// Folds text for instant local filtering by lowercasing, stripping diacritics, and collapsing
/// whitespace to single spaces.
pub fn fold_search(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;

    for ch in s.chars() {
        if is_combining_mark(ch) {
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        if let Some(folded) = fold_diacritic_char(ch) {
            out.push_str(folded);
        } else {
            for lower in ch.to_lowercase() {
                if !is_combining_mark(lower) {
                    out.push(lower);
                }
            }
        }
    }

    out
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

fn fold_diacritic_char(ch: char) -> Option<&'static str> {
    let mapped = match ch {
        // Latin-1 Supplement
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => "a",
        'Æ' | 'æ' => "ae",
        'Ç' | 'ç' => "c",
        'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' => "e",
        'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' => "i",
        'Ð' | 'ð' => "d",
        'Ñ' | 'ñ' => "n",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => "o",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' => "u",
        'Ý' | 'ý' | 'ÿ' => "y",
        'Þ' | 'þ' => "th",
        'ß' | 'ẞ' => "ss",
        // Latin Extended-A
        'Ā' | 'ā' | 'Ă' | 'ă' | 'Ą' | 'ą' => "a",
        'Ć' | 'ć' | 'Ĉ' | 'ĉ' | 'Ċ' | 'ċ' | 'Č' | 'č' => "c",
        'Ď' | 'ď' | 'Đ' | 'đ' => "d",
        'Ē' | 'ē' | 'Ĕ' | 'ĕ' | 'Ė' | 'ė' | 'Ę' | 'ę' | 'Ě' | 'ě' => "e",
        'Ĝ' | 'ĝ' | 'Ğ' | 'ğ' | 'Ġ' | 'ġ' | 'Ģ' | 'ģ' => "g",
        'Ĥ' | 'ĥ' | 'Ħ' | 'ħ' => "h",
        'Ĩ' | 'ĩ' | 'Ī' | 'ī' | 'Ĭ' | 'ĭ' | 'Į' | 'į' | 'İ' | 'ı' => "i",
        'Ĳ' | 'ĳ' => "ij",
        'Ĵ' | 'ĵ' => "j",
        'Ķ' | 'ķ' | 'ĸ' => "k",
        'Ĺ' | 'ĺ' | 'Ļ' | 'ļ' | 'Ľ' | 'ľ' | 'Ŀ' | 'ŀ' | 'Ł' | 'ł' => "l",
        'Ń' | 'ń' | 'Ņ' | 'ņ' | 'Ň' | 'ň' | 'ŉ' | 'Ŋ' | 'ŋ' => "n",
        'Ō' | 'ō' | 'Ŏ' | 'ŏ' | 'Ő' | 'ő' => "o",
        'Œ' | 'œ' => "oe",
        'Ŕ' | 'ŕ' | 'Ŗ' | 'ŗ' | 'Ř' | 'ř' => "r",
        'Ś' | 'ś' | 'Ŝ' | 'ŝ' | 'Ş' | 'ş' | 'Š' | 'š' => "s",
        'Ţ' | 'ţ' | 'Ť' | 'ť' | 'Ŧ' | 'ŧ' => "t",
        'Ũ' | 'ũ' | 'Ū' | 'ū' | 'Ŭ' | 'ŭ' | 'Ů' | 'ů' | 'Ű' | 'ű' | 'Ų' | 'ų' => "u",
        'Ŵ' | 'ŵ' => "w",
        'Ŷ' | 'ŷ' | 'Ÿ' => "y",
        'Ź' | 'ź' | 'Ż' | 'ż' | 'Ž' | 'ž' => "z",
        // Common Latin Extended-B & Vietnamese (Latin Extended Additional)
        'Ǎ' | 'ǎ' | '\u{1EA0}'..='\u{1EB7}' => "a",
        '\u{1EB8}'..='\u{1EC7}' => "e",
        'Ǐ' | 'ǐ' | '\u{1EC8}'..='\u{1ECB}' => "i",
        'Ơ' | 'ơ' | 'Ǒ' | 'ǒ' | '\u{1ECC}'..='\u{1EE3}' => "o",
        'Ư' | 'ư' | 'Ǔ' | 'ǔ' | '\u{1EE4}'..='\u{1EF1}' => "u",
        '\u{1EF2}'..='\u{1EF9}' => "y",
        'Ș' | 'ș' => "s",
        'Ț' | 'ț' => "t",
        // Common Cyrillic & Greek accented forms
        'Ё' | 'ё' => "е",
        'Й' | 'й' => "и",
        'Ά' | 'ά' => "α",
        'Έ' | 'έ' => "ε",
        'Ή' | 'ή' => "η",
        'Ί' | 'ί' | 'Ϊ' | 'ϊ' | 'ΐ' => "ι",
        'Ό' | 'ό' => "ο",
        'Ύ' | 'ύ' | 'Ϋ' | 'ϋ' | 'ΰ' => "υ",
        'Ώ' | 'ώ' => "ω",
        _ => return None,
    };
    Some(mapped)
}

static LH_SIZE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"=w\d+-h\d+[^/?#]*").expect("valid thumbnail size regex"));

fn is_lh_google_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    let Some(sub) = lower.strip_suffix(".googleusercontent.com") else {
        return false;
    };
    sub.strip_prefix("lh")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Rewrites `lh3.googleusercontent.com` (and sibling `lhN.googleusercontent.com`) thumbnail URLs
/// containing `=w...-h...` dimensions to `=w{px}-h{px}-l90-rj`.
///
/// Leaves all non-`lh*.googleusercontent.com` URLs and URLs without `=w...-h...` untouched.
pub fn sized_thumb(url: &str, px: u32) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_string();
    };
    let Some(host) = parsed.host_str() else {
        return url.to_string();
    };
    if !is_lh_google_host(host) || !LH_SIZE_RE.is_match(url) {
        return url.to_string();
    }
    let size = px.max(1);
    let replacement = format!("=w{size}-h{size}-l90-rj");
    LH_SIZE_RE.replace(url, replacement.as_str()).into_owned()
}

fn is_podcast_id(id: &str) -> bool {
    let bare = normalize_playlist_id(id.trim());
    bare.starts_with("MPSP")
}

fn has_podcast_browse(target: &BrowseTarget) -> bool {
    target.kind == Some(ItemKind::Podcast) || is_podcast_id(&target.id)
}

fn is_music_album_browse(target: &BrowseTarget) -> bool {
    target.kind == Some(ItemKind::Album) || target.id.starts_with("MPREb_")
}

fn is_album_list(id: &str) -> bool {
    let id = normalize_playlist_id(id);
    id.starts_with("OLAK5uy_") || id.starts_with("MPREb_")
}

/// Returns `true` when `track` is identified as a podcast episode.
///
/// Checks explicit [`VideoType::PodcastEpisode`], `MPSP`/`MPSPP` playlist or browse IDs, and a
/// `> 20 min` heuristic for non-music single-channel items.
pub fn is_podcast_track(track: &Track) -> bool {
    if track.video_type == VideoType::PodcastEpisode {
        return true;
    }
    if track.playlist_id.as_deref().is_some_and(is_podcast_id) {
        return true;
    }
    if track
        .album
        .as_ref()
        .and_then(|album| album.browse.as_ref())
        .is_some_and(has_podcast_browse)
    {
        return true;
    }
    if track
        .artists
        .iter()
        .filter_map(|artist| artist.browse.as_ref())
        .any(has_podcast_browse)
    {
        return true;
    }

    if track.is_live || track.duration_seconds <= PODCAST_HEURISTIC_SECS {
        return false;
    }
    if matches!(
        track.video_type,
        VideoType::MusicAudio | VideoType::MusicUploaded
    ) {
        return false;
    }
    if track
        .album
        .as_ref()
        .and_then(|album| album.browse.as_ref())
        .is_some_and(is_music_album_browse)
    {
        return false;
    }
    if track.artists.len() > 1 {
        return false;
    }
    if track.author.ends_with(" - Topic")
        || track
            .artists
            .first()
            .is_some_and(|artist| artist.text.ends_with(" - Topic"))
    {
        return false;
    }

    track.channel_id.as_deref().is_some_and(|id| !id.is_empty())
        || track.artists.len() == 1
        || !track.author.trim().is_empty()
}

/// Returns `true` when a historical [`PlayRecord`] represents a podcast episode.
///
/// Checks the explicit `is_podcast` flag, `MPSP`/`MPSPP` playlist or browse IDs, and a `> 20 min`
/// heuristic for single non-music channel plays.
pub fn is_podcast_play(record: &PlayRecord) -> bool {
    if record.is_podcast {
        return true;
    }
    if record.playlist_id.as_deref().is_some_and(is_podcast_id) {
        return true;
    }
    if record
        .album
        .as_ref()
        .and_then(|album| album.browse.as_ref())
        .is_some_and(has_podcast_browse)
    {
        return true;
    }
    if record
        .artists
        .iter()
        .filter_map(|artist| artist.browse.as_ref())
        .any(has_podcast_browse)
    {
        return true;
    }

    if record.seconds <= PODCAST_HEURISTIC_SECS {
        return false;
    }
    if record
        .album
        .as_ref()
        .and_then(|album| album.browse.as_ref())
        .is_some_and(is_music_album_browse)
    {
        return false;
    }
    if record.artists.len() > 1 {
        return false;
    }
    if record
        .artists
        .first()
        .is_some_and(|artist| artist.text.ends_with(" - Topic"))
    {
        return false;
    }

    record
        .channel_id
        .as_deref()
        .is_some_and(|id| !id.is_empty())
        || record.artists.len() == 1
}

fn browse_kind_from_id(id: &str) -> Option<ItemKind> {
    if id.starts_with("MPREb_") {
        Some(ItemKind::Album)
    } else if is_podcast_id(id) {
        Some(ItemKind::Podcast)
    } else if id.starts_with("VL") {
        Some(ItemKind::Playlist)
    } else if id.starts_with("UC") {
        Some(ItemKind::Artist)
    } else {
        None
    }
}

fn is_valid_id_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn query_param(parsed: &Url, key: &str) -> Option<String> {
    parsed
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
}

/// Parses a YouTube Music or YouTube URL into a normalized [`Endpoint`].
///
/// Supports:
/// - `music.youtube.com/watch?v=...&list=...` (and `youtube.com` / `www.youtube.com` / `m.youtube.com`)
/// - `/playlist?list=...`
/// - `/browse/<id>`
/// - `/channel/<id>`
/// - `/podcast/<id>`
/// - `youtu.be/<video_id>` (with optional `?list=...`)
pub fn parse_ytm_url(input: &str) -> Option<Endpoint> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let schemes = ["http://", "https://", "ytmusic://", "ytmd://"];
    let parsed = if schemes.iter().any(|scheme| trimmed.starts_with(scheme)) {
        Url::parse(trimmed).ok()?
    } else {
        let lower = trimmed.to_ascii_lowercase();
        let looks_like_yt_host = [
            "music.youtube.com/",
            "www.youtube.com/",
            "youtube.com/",
            "m.youtube.com/",
            "youtu.be/",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix));
        if !looks_like_yt_host {
            return None;
        }
        Url::parse(&format!("https://{trimmed}")).ok()?
    };

    // `ytmd://play/<song>/<list>`, as Electron takes it
    if matches!(parsed.scheme(), "ytmusic" | "ytmd") {
        let mut ids = parsed.path().split('/').filter(|id| is_valid_id_token(id));
        let video_id = ids.next().filter(|_| parsed.host_str() == Some("play"))?;
        return Some(Endpoint::Watch(WatchEndpoint {
            video_id: Some(video_id.to_owned()),
            playlist_id: ids.next().map(str::to_owned),
            params: None,
            index: None,
        }));
    }
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }

    let host = parsed.host_str()?.to_ascii_lowercase();
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|segs| segs.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();

    if host == "youtu.be" {
        let video_id = *segments.first()?;
        if !is_valid_id_token(video_id) {
            return None;
        }
        let playlist_id = query_param(&parsed, "list");
        let params = query_param(&parsed, "params");
        let index = query_param(&parsed, "index").and_then(|v| v.parse::<usize>().ok());
        return Some(Endpoint::Watch(WatchEndpoint {
            video_id: Some(video_id.to_string()),
            playlist_id,
            params,
            index,
        }));
    }

    if !matches!(
        host.as_str(),
        "music.youtube.com" | "youtube.com" | "www.youtube.com" | "m.youtube.com"
    ) {
        return None;
    }

    match segments.as_slice() {
        ["watch"] => {
            let video_id = query_param(&parsed, "v").filter(|id| is_valid_id_token(id));
            let playlist_id = query_param(&parsed, "list");
            if video_id.is_none() && playlist_id.is_none() {
                return None;
            }
            let params = query_param(&parsed, "params");
            let index = query_param(&parsed, "index").and_then(|v| v.parse::<usize>().ok());
            Some(Endpoint::Watch(WatchEndpoint {
                video_id,
                playlist_id,
                params,
                index,
            }))
        }
        ["shorts" | "embed", video_id, ..] => {
            if !is_valid_id_token(video_id) {
                return None;
            }
            let playlist_id = query_param(&parsed, "list");
            let params = query_param(&parsed, "params");
            let index = query_param(&parsed, "index").and_then(|v| v.parse::<usize>().ok());
            Some(Endpoint::Watch(WatchEndpoint {
                video_id: Some((*video_id).to_string()),
                playlist_id,
                params,
                index,
            }))
        }
        ["playlist"] => {
            let list = query_param(&parsed, "list")?;
            let params = query_param(&parsed, "params");
            let (browse_id, kind) = if is_podcast_id(&list) {
                (normalize_playlist_id(&list).to_string(), ItemKind::Podcast)
            } else if list.starts_with("VL") || list.starts_with("MPRE") || list.starts_with("FE") {
                (list, ItemKind::Playlist)
            } else {
                (format!("VL{list}"), ItemKind::Playlist)
            };
            Some(Endpoint::Browse(BrowseTarget {
                id: browse_id,
                params,
                kind: Some(kind),
            }))
        }
        ["browse", browse_id, ..] => {
            if browse_id.is_empty() {
                return None;
            }
            let params = query_param(&parsed, "params");
            let kind = browse_kind_from_id(browse_id);
            Some(Endpoint::Browse(BrowseTarget {
                id: (*browse_id).to_string(),
                params,
                kind,
            }))
        }
        ["channel", channel_id, ..] => {
            if channel_id.is_empty() {
                return None;
            }
            let params = query_param(&parsed, "params");
            Some(Endpoint::Browse(BrowseTarget {
                id: (*channel_id).to_string(),
                params,
                kind: Some(ItemKind::Artist),
            }))
        }
        ["podcast", podcast_id, ..] => {
            if podcast_id.is_empty() {
                return None;
            }
            let params = query_param(&parsed, "params");
            Some(Endpoint::Browse(BrowseTarget {
                id: (*podcast_id).to_string(),
                params,
                kind: Some(ItemKind::Podcast),
            }))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Link;

    fn make_track(id: &str) -> Track {
        Track {
            id: id.to_string(),
            title: format!("Track {id}"),
            author: "Artist".to_string(),
            artists: vec![Link {
                text: "Artist".to_string(),
                browse: None,
            }],
            album: None,
            channel_id: None,
            duration_seconds: 210,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Unknown,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    fn make_queue_item(id: &str, automix: bool) -> QueueItem {
        QueueItem {
            track: make_track(id),
            set_video_id: Some(format!("set_{id}")),
            counterpart_id: None,
            is_automix: automix,
        }
    }

    #[test]
    fn only_songs_that_do_not_belong_together_fade() {
        let song = |id: &str, album: &str, list: &str| {
            let mut item = make_queue_item(id, false);
            item.track.album = (!album.is_empty()).then(|| Link {
                text: "Album".to_owned(),
                browse: Some(BrowseTarget {
                    id: album.to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            });
            item.track.playlist_id = Some(list.to_owned());
            item
        };
        let mut episode = song("episode", "", "");
        episode.track.video_type = VideoType::PodcastEpisode;
        let songs = [
            (song("a", "MPREb_1", "PL1"), false),
            (song("b", "MPREb_1", "PL1"), true),
            (song("c", "MPREb_2", "OLAK5uy_3"), false),
            // As on the page of an album, and then in an ordinary list
            (song("d", "", "OLAK5uy_3"), true),
            (song("e", "", "PL1"), true),
            (song("f", "", "PL1"), false),
            (episode, false),
        ];
        let mut queue = QueueManager::new();
        let items = songs.iter().map(|(item, _)| item.clone());
        queue.set_queue(items.collect(), None, None);
        for (place, (item, may_fade)) in songs.iter().enumerate() {
            queue.current_index = Some(place);
            assert_eq!(queue.may_fade(), *may_fade, "{}", item.track.id);
        }

        // In any other order an album is just songs, and a repeated one begins anew
        queue.current_index = Some(0);
        queue.shuffle = true;
        assert!(queue.may_fade());
        queue.shuffle = false;
        queue.repeat = RepeatMode::One;
        assert!(queue.may_fade());

        // Only the queue knows what the songs belong to
        let bare = vec![make_queue_item("g", false), make_queue_item("h", false)];
        queue.repeat = RepeatMode::None;
        queue.set_queue(bare.clone(), Some(0), Some("OLAK5uy_4".to_owned()));
        assert!(!queue.may_fade());
        queue.set_queue(bare, Some(0), Some("PL1".to_owned()));
        assert!(queue.may_fade());
    }

    #[test]
    fn a_song_goes_where_it_is_dropped() {
        let queue = |ids: &[&str], current| {
            let mut queue = QueueManager::new();
            let items = ids.iter().map(|id| {
                let item = make_catalog_item(id, ItemKind::Song, false);
                let mut item = QueueManager::queue_item_from_item(&item).unwrap();
                item.is_automix = id.starts_with('~');
                item
            });
            queue.items = items.collect();
            queue.current_index = current;
            queue
        };
        let ids = |queue: &QueueManager| {
            let ids: Vec<_> = queue
                .items
                .iter()
                .map(|item| item.track.id.clone())
                .collect();
            (ids.join(" "), queue.current_index)
        };
        let new = |id: &str| {
            QueueManager::queue_item_from_item(&make_catalog_item(id, ItemKind::Song, false))
                .unwrap()
        };

        let mut q = queue(&["a", "b", "c", "~d"], Some(0));
        assert_eq!((q.own_end(), QueueManager::new().own_end()), (3, 0));
        q.insert(new("x"), 2);
        assert_eq!(ids(&q), ("a b x c ~d".into(), Some(0)));
        q.insert(new("y"), 0);
        assert_eq!(ids(&q), ("y a b x c ~d".into(), Some(1)));
        q.insert(new("z"), 99);
        assert_eq!(ids(&q), ("y a b x c ~d z".into(), Some(1)));

        // Down, up, and to where it is already
        let mut q = queue(&["a", "b", "c", "d"], Some(0));
        assert!(q.move_before(1, 4));
        assert_eq!(ids(&q), ("a c d b".into(), Some(0)));
        assert!(q.move_before(3, 1));
        assert_eq!(ids(&q), ("a b c d".into(), Some(0)));
        assert!(!q.move_before(2, 2) && !q.move_before(2, 3) && !q.move_before(9, 1));

        // One that has played, and one that is suggested
        let mut q = queue(&["a", "b", "c", "~d"], Some(1));
        assert!(q.move_before(0, 3));
        assert_eq!(ids(&q), ("b c a ~d".into(), Some(0)));
        assert!(q.move_before(3, 3) && !q.items[3].is_automix);

        // The rest of a list comes before what is suggested, mixed in with shuffle on
        let mut q = queue(&["a", "b", "~d"], Some(0));
        let mut suggested = new("e");
        suggested.is_automix = true;
        q.extend(vec![new("x"), suggested, new("y")], 1);
        assert_eq!(ids(&q), ("a b x y ~d e".into(), Some(0)));
        let first: Vec<String> = (0..30).map(|n| format!("f{n}")).collect();
        let mut q = queue(
            &first.iter().map(String::as_str).collect::<Vec<_>>(),
            Some(0),
        );
        q.toggle_shuffle(5);
        let more: Vec<String> = (0..30).map(|n| format!("s{n}")).collect();
        q.extend(more.iter().map(|id| new(id)).collect(), 9);
        assert_eq!((q.len(), q.items[0].track.id.as_str()), (60, "f0"));
        let early = q.items[1..30].iter();
        assert!(early.filter(|item| item.track.id.starts_with('s')).count() > 5);
        q.toggle_shuffle(5);
        assert_eq!(ids(&q).0, [first, more].concat().join(" "));

        // What was played and what is suggested stays
        let mut q = queue(&["a", "b", "c", "d", "~e"], Some(1));
        assert_eq!(q.clear_upcoming(), 2);
        assert_eq!(ids(&q), ("a b ~e".into(), Some(1)));
        assert_eq!(q.clear_upcoming(), 0);

        // Without shuffle it follows the same song
        let mut q = queue(&["a", "b", "c", "d"], Some(0));
        q.toggle_shuffle(7);
        let before = q.items[1].track.id.clone();
        q.insert(new("x"), 2);
        q.toggle_shuffle(7);
        let (order, _) = ids(&q);
        assert!(order.contains(&format!("{before} x")), "{order}");
    }

    fn make_catalog_item(id: &str, kind: ItemKind, unavailable: bool) -> Item {
        Item {
            key: format!("key_{id}"),
            kind,
            title: format!("Title {id}"),
            artists: vec![Link {
                text: "Artist One".to_string(),
                browse: Some(BrowseTarget {
                    id: "UCartist123".to_string(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Album One".to_string(),
                browse: Some(BrowseTarget {
                    id: "MPREb_album1".to_string(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            duration: Some("3:45".to_string()),
            unavailable,
            video_id: if kind.is_playable_track() {
                Some(id.to_string())
            } else {
                None
            },
            playlist_id: Some("PLtest".to_string()),
            set_video_id: Some(format!("sv_{id}")),
            like_status: Some(LikeStatus::Like),
            ..Item::default()
        }
    }

    #[test]
    fn settler_blocks_stale_snapshots_until_expected_arrives_or_times_out() {
        let mut settler = Settler::new();
        let t0 = Instant::now();
        assert!(!settler.is_pending(t0));
        assert!(settler.accepts(Some("v_old"), Some("PL_old"), t0));

        let g1 = settler.expect_track_at("v_new", Some("VLPL_new".into()), t0);
        assert_eq!(g1, 1);
        assert!(settler.is_pending(t0));
        assert!(settler.is_pending(t0 + Duration::from_secs(7)));

        // Stale track, empty state, and stale playlist snapshots must all be rejected.
        assert!(!settler.accepts(
            Some("v_old"),
            Some("PL_old"),
            t0 + Duration::from_millis(100)
        ));
        assert!(!settler.accepts(None, None, t0 + Duration::from_millis(200)));
        assert!(!settler.accepts(
            Some("v_new"),
            Some("PL_old"),
            t0 + Duration::from_millis(300)
        ));

        // Matching track + normalized playlist settles and clears pending state.
        assert!(settler.accepts(
            Some("v_new"),
            Some("PL_new"),
            t0 + Duration::from_millis(400)
        ));
        assert!(!settler.is_pending(t0 + Duration::from_millis(400)));
        // Subsequent auto-advance snapshots flow freely once settled.
        assert!(settler.accepts(
            Some("v_next"),
            Some("PL_new"),
            t0 + Duration::from_millis(500)
        ));

        // Playlist-only expectation accepts any track once playlist matches, or expires after 8s.
        let g2 = settler.expect_playlist_at("VLPL_album", t0);
        assert_eq!(g2, 2);
        assert!(!settler.accepts(Some("v_old"), Some("PL_other"), t0 + Duration::from_secs(2)));
        assert!(settler.accepts(Some("v_old"), Some("PL_other"), t0 + Duration::from_secs(8)));
        assert!(!settler.is_pending(t0 + Duration::from_secs(8)));
    }

    #[test]
    fn queue_shuffle_and_unshuffle_roundtrip_preserves_current_track() {
        let mut q = QueueManager::new();
        let items: Vec<_> = ["a", "b", "c", "d", "e", "f"]
            .into_iter()
            .map(|id| make_queue_item(id, false))
            .collect();
        q.set_queue(items, Some(2), Some("PL_orig".into()));
        assert_eq!(q.current().unwrap().track.id, "c");

        q.toggle_shuffle(12345);
        assert!(q.shuffle);
        assert_eq!(q.current_index, Some(0));
        assert_eq!(q.current().unwrap().track.id, "c");
        assert_eq!(q.items.len(), 6);

        // Advance to a shuffled track, then turn shuffle off; current_index should follow it.
        q.step_next();
        let playing_id = q.current().unwrap().track.id.clone();
        assert_ne!(playing_id, "c");

        q.toggle_shuffle(12345);
        assert!(!q.shuffle);
        assert!(q.unshuffled.is_none());
        let restored_ids: Vec<&str> = q.items.iter().map(|i| i.track.id.as_str()).collect();
        assert_eq!(restored_ids, vec!["a", "b", "c", "d", "e", "f"]);
        assert_eq!(q.current().unwrap().track.id, playing_id);
    }

    #[test]
    fn queue_move_item_keeps_current_index_accurate_for_all_positions() {
        for initial_cur in 0..5 {
            for from in 0..5 {
                for to in 0..5 {
                    let mut q = QueueManager::new();
                    let items: Vec<_> = ["0", "1", "2", "3", "4"]
                        .into_iter()
                        .map(|id| make_queue_item(id, false))
                        .collect();
                    q.set_queue(items, Some(initial_cur), None);
                    let expected_id = q.current().unwrap().track.id.clone();

                    assert!(q.move_item(from, to));
                    assert_eq!(
                        q.current().unwrap().track.id,
                        expected_id,
                        "mismatch for cur={initial_cur}, from={from}, to={to}"
                    );
                }
            }
        }
        let mut q = QueueManager::new();
        assert!(!q.move_item(0, 1));
    }

    #[test]
    fn queue_play_next_and_add_to_queue_respect_current_and_automix() {
        let mut q = QueueManager::new();
        q.set_queue(
            vec![
                make_queue_item("s0", false),
                make_queue_item("s1", false),
                make_queue_item("a0", true),
                make_queue_item("a1", true),
            ],
            Some(0),
            None,
        );

        q.play_next(make_queue_item("pn", false));
        assert_eq!(q.current_index, Some(0));
        assert_eq!(q.current().unwrap().track.id, "s0");

        q.add_to_queue(make_queue_item("q1", false));
        q.add_to_queue(make_queue_item("q2", false));
        assert_eq!(q.current_index, Some(0));

        let ids: Vec<&str> = q.items.iter().map(|i| i.track.id.as_str()).collect();
        assert_eq!(ids, vec!["s0", "pn", "s1", "q1", "q2", "a0", "a1"]);

        // Even when currently playing inside automix, add_to_queue inserts after current before remaining automix.
        q.current_index = Some(5); // playing "a0"
        q.add_to_queue(make_queue_item("q3", false));
        assert_eq!(q.current_index, Some(5));
        assert_eq!(q.current().unwrap().track.id, "a0");
        assert_eq!(q.items[6].track.id, "q3");
        assert_eq!(q.items[7].track.id, "a1");
    }

    #[test]
    fn queue_step_prev_repeat_remove_and_clear_upcoming() {
        let mut q = QueueManager::new();
        q.set_queue(
            vec![
                make_queue_item("t0", false),
                make_queue_item("t1", false),
                make_queue_item("t2", false),
            ],
            Some(1),
            None,
        );

        // > 3.0s restarts current without changing index.
        assert_eq!(q.step_prev(3.5), PrevAction::RestartCurrent);
        assert_eq!(q.current_index, Some(1));

        // <= 3.0s switches to previous track.
        assert_eq!(q.step_prev(2.5), PrevAction::SwitchTo(0));
        assert_eq!(q.current_index, Some(0));

        // At index 0 under RepeatMode::None restarts current; under RepeatMode::All wraps to last.
        assert_eq!(q.step_prev(1.0), PrevAction::RestartCurrent);
        assert_eq!(q.cycle_repeat(), RepeatMode::All);
        assert_eq!(q.step_prev(1.0), PrevAction::SwitchTo(2));

        // RepeatMode::One: advance stays on current, explicit step_next advances.
        assert_eq!(q.cycle_repeat(), RepeatMode::One);
        q.current_index = Some(0);
        assert_eq!(q.advance().unwrap().track.id, "t0");
        assert_eq!(q.step_next().unwrap().track.id, "t1");

        // Removing above current shifts current_index left.
        assert_eq!(q.remove_item(0).unwrap().track.id, "t0");
        assert_eq!(q.current_index, Some(0));
        assert_eq!(q.current().unwrap().track.id, "t1");

        q.clear_upcoming();
        assert_eq!(q.items.len(), 1);
        assert_eq!(q.current_index, Some(0));
        assert_eq!(q.current().unwrap().track.id, "t1");

        // track_from_item extracts metadata cleanly.
        let song = make_catalog_item("vid99", ItemKind::Song, false);
        let track = QueueManager::track_from_item(&song).unwrap();
        assert_eq!(track.id, "vid99");
        assert_eq!(track.author, "Artist One");
        assert_eq!(track.channel_id.as_deref(), Some("UCartist123"));
        assert_eq!(track.duration_seconds, 225);
        assert_eq!(track.video_type, VideoType::MusicAudio);
    }

    #[test]
    fn ab_loop_seek_guard_prevents_double_seeks() {
        let mut ab = AbLoop::new();
        let t0 = Instant::now();

        ab.set_a(10.0);
        assert!(ab.set_b(30.0, t0));
        assert_eq!(ab.bounds(), Some((10.0, 30.0)));

        // Within 500ms guard right after set_b, should_loop must NOT fire.
        assert_eq!(ab.should_loop(30.2, t0 + Duration::from_millis(200)), None);

        // After 500ms guard expires and position reaches B, loop triggers once and re-arms guard.
        let t1 = t0 + Duration::from_millis(600);
        assert_eq!(ab.should_loop(30.05, t1), Some(10.0));

        // Second rapid tick before seek completes must be suppressed by the newly armed guard!
        assert_eq!(ab.should_loop(30.15, t1 + Duration::from_millis(100)), None);
        assert_eq!(ab.should_loop(30.25, t1 + Duration::from_millis(499)), None);

        // Once guard expires again, reaching B triggers normally.
        let t2 = t1 + Duration::from_millis(500);
        assert_eq!(ab.should_loop(30.0, t2), Some(10.0));

        // Manual seek notification also suppresses loop trigger for 500ms.
        let t3 = t2 + Duration::from_secs(2);
        ab.notify_seek(t3);
        assert_eq!(ab.should_loop(31.0, t3 + Duration::from_millis(250)), None);

        // Zero-length loop is rejected cleanly.
        ab.clear();
        ab.set_a(15.0);
        assert!(!ab.set_b(15.0, t3));
        assert!(!ab.set_b(12.0, t3));
        assert_eq!(ab.bounds(), None);
    }

    #[test]
    fn sleep_timer_preserves_mute_during_fade_and_formats_labels() {
        let t0 = Instant::now();

        // 1. Muted player must NEVER receive a fade_volume (prevents unmuting!).
        let mut muted_timer = SleepTimer::new();
        muted_timer.start_duration(Duration::from_secs(30), t0);
        assert_eq!(muted_timer.minutes_left(t0), Some(1));

        match muted_timer.tick(t0 + Duration::from_secs(20), 0.8, true) {
            SleepTick::Remaining { secs, fade_volume } => {
                assert!((secs - 10.0).abs() < 0.01);
                assert_eq!(fade_volume, None);
            }
            other => panic!("expected Remaining, got {other:?}"),
        }
        assert_eq!(muted_timer.saved_volume, None);
        assert_eq!(
            muted_timer.tick(t0 + Duration::from_secs(30), 0.8, true),
            SleepTick::Expired
        );

        // 2. Unmuted player fades linearly over the final 20s and preserves saved_volume.
        let mut timer = SleepTimer::new();
        timer.start_minutes(12, t0);
        assert_eq!(timer.minutes_left(t0), Some(12));
        assert_eq!(
            timer.tick(t0 + Duration::from_secs(60), 0.8, false),
            SleepTick::Remaining {
                secs: 660.0,
                fade_volume: None
            }
        );

        // At 10s left (halfway through 20s fade), fade volume is 0.4 and saved_volume is 0.8.
        let at_10s_left = t0 + Duration::from_secs(12 * 60 - 10);
        assert_eq!(timer.minutes_left(at_10s_left), Some(1));
        match timer.tick(at_10s_left, 0.8, false) {
            SleepTick::Remaining { secs, fade_volume } => {
                assert!((secs - 10.0).abs() < 0.01);
                assert!((fade_volume.unwrap() - 0.4).abs() < 0.001);
            }
            other => panic!("expected Remaining with fade, got {other:?}"),
        }
        assert_eq!(timer.saved_volume, Some(0.8));

        // Subsequent tick passing already-faded volume still scales from saved_volume (0.8)!
        let at_5s_left = t0 + Duration::from_secs(12 * 60 - 5);
        match timer.tick(at_5s_left, 0.4, false) {
            SleepTick::Remaining { fade_volume, .. } => {
                assert!((fade_volume.unwrap() - 0.2).abs() < 0.001);
            }
            other => panic!("expected Remaining with fade, got {other:?}"),
        }
        assert_eq!(timer.cancel(), Some(0.8));
        assert!(!timer.is_active());

        // 3. Hour formatting and EndOfTrack mode.
        timer.start_minutes(65, t0);
        assert_eq!(timer.minutes_left(t0), Some(65));
        timer.start_after_track();
        assert_eq!(timer.minutes_left(t0), None);
        assert!(timer.on_track_ended());
        assert!(!timer.is_active());
    }

    #[test]
    fn formatting_folding_thumbnails_and_podcast_detection() {
        assert_eq!(clock(-5.0), "0:00");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(225.0), "3:45");
        assert_eq!(clock(3725.0), "1:02:05");

        assert_eq!(duration_text(0), "0\u{00A0}min");
        assert_eq!(duration_text(1), "< 1\u{00A0}min");
        assert_eq!(duration_text(29), "< 1\u{00A0}min");
        assert_eq!(duration_text(30), "1\u{00A0}min");
        assert_eq!(duration_text(60), "1\u{00A0}min");
        assert_eq!(duration_text(42 * 60), "42\u{00A0}min");
        assert_eq!(
            duration_text(2 * 3600 + 15 * 60),
            "2\u{00A0}h 15\u{00A0}min"
        );

        assert_eq!(parse_duration_str("3:45"), 225);
        assert_eq!(parse_duration_str("1:02:05"), 3725);
        assert_eq!(parse_duration_str("2024"), 0);
        assert_eq!(parse_duration_str("invalid"), 0);

        assert_eq!(fold_search("  Beyoncé   —  Café  "), "beyonce — cafe");
        assert_eq!(fold_search("Sigur Rós & Björk"), "sigur ros & bjork");
        assert_eq!(fold_search("e\u{0301}te\u{0301}\t\n2025"), "ete 2025");

        assert_eq!(
            sized_thumb(
                "https://lh3.googleusercontent.com/abc123=w60-h60-l90-rj",
                544
            ),
            "https://lh3.googleusercontent.com/abc123=w544-h544-l90-rj"
        );
        let non_lh3 = "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg";
        assert_eq!(sized_thumb(non_lh3, 544), non_lh3);

        // Podcast detection for Track and PlayRecord.
        let mut podcast_track = make_track("ep1");
        podcast_track.video_type = VideoType::PodcastEpisode;
        assert!(is_podcast_track(&podcast_track));

        let mut mpsp_track = make_track("ep2");
        mpsp_track.playlist_id = Some("MPSPPxyz123".into());
        assert!(is_podcast_track(&mpsp_track));

        let mut long_unknown = make_track("ep3");
        long_unknown.video_type = VideoType::Unknown;
        long_unknown.duration_seconds = 35 * 60;
        long_unknown.channel_id = Some("UCshow123".into());
        assert!(is_podcast_track(&long_unknown));

        let mut long_music = make_track("symphony");
        long_music.video_type = VideoType::MusicAudio;
        long_music.duration_seconds = 35 * 60;
        assert!(!is_podcast_track(&long_music));

        let play_flag = PlayRecord {
            at_ms: 0,
            video_id: "ep1".into(),
            title: "Episode 1".into(),
            artists: Vec::new(),
            album: None,
            thumb: None,
            seconds: 120,
            is_podcast: true,
            playlist_id: None,
            channel_id: None,
        };
        assert!(is_podcast_play(&play_flag));

        let play_long = PlayRecord {
            is_podcast: false,
            seconds: 1800,
            channel_id: Some("UCpod1".into()),
            ..play_flag.clone()
        };
        assert!(is_podcast_play(&play_long));

        let play_short_song = PlayRecord {
            is_podcast: false,
            seconds: 200,
            channel_id: Some("UCband1".into()),
            ..play_flag
        };
        assert!(!is_podcast_play(&play_short_song));
    }

    #[test]
    fn parse_ytm_url_handles_watch_playlist_browse_channel_and_short_links() {
        assert_eq!(
            parse_ytm_url("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ"),
            Some(Endpoint::Watch(WatchEndpoint {
                video_id: Some("dQw4w9WgXcQ".into()),
                playlist_id: Some("RDAMVMdQw4w9WgXcQ".into()),
                params: None,
                index: None,
            }))
        );

        assert_eq!(
            parse_ytm_url("https://youtu.be/dQw4w9WgXcQ?list=PL123"),
            Some(Endpoint::Watch(WatchEndpoint {
                video_id: Some("dQw4w9WgXcQ".into()),
                playlist_id: Some("PL123".into()),
                params: None,
                index: None,
            }))
        );

        assert_eq!(
            parse_ytm_url("https://music.youtube.com/playlist?list=PLabc123"),
            Some(Endpoint::Browse(BrowseTarget {
                id: "VLPLabc123".into(),
                params: None,
                kind: Some(ItemKind::Playlist),
            }))
        );

        assert_eq!(
            parse_ytm_url("https://music.youtube.com/browse/MPREb_xyz789"),
            Some(Endpoint::Browse(BrowseTarget {
                id: "MPREb_xyz789".into(),
                params: None,
                kind: Some(ItemKind::Album),
            }))
        );

        assert_eq!(
            parse_ytm_url("https://music.youtube.com/channel/UC999abc"),
            Some(Endpoint::Browse(BrowseTarget {
                id: "UC999abc".into(),
                params: None,
                kind: Some(ItemKind::Artist),
            }))
        );

        assert_eq!(
            parse_ytm_url("https://example.com/watch?v=dQw4w9WgXcQ"),
            None
        );
        assert_eq!(parse_ytm_url("not a url"), None);

        let played = |link: &str| match parse_ytm_url(link) {
            Some(Endpoint::Watch(ep)) => (ep.video_id, ep.playlist_id),
            other => panic!("{other:?}"),
        };
        let id = |id: &str| Some(id.to_owned());
        assert_eq!(played("ytmusic://play/abc"), (id("abc"), None));
        assert_eq!(played("ytmd://play/abc/PL1"), (id("abc"), id("PL1")));
        assert_eq!(parse_ytm_url("ytmusic://quit/abc"), None);
    }
}

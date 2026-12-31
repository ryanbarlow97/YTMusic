//! Several songs of a list at once, picked with ctrl or shift and a click, or with the keyboard.

use std::collections::HashSet;

use iced::Element;
use iced::keyboard::Modifiers;
use ytmusic_core::{Item, Route, SectionLayout};

use crate::root::MAIN_SCROLLABLE_ID;
use crate::state::{UiMessage, UiState};
use crate::widgets::drag::song_id;
use crate::widgets::key_list::{Keys, Press, Ring, key_list};
use crate::widgets::track_table::{SongRows, TRACK_ROW_HEIGHT, sort_track_indices};

/// What lies over the page above and below the songs that the keyboard goes to.
const COVERED: (f32, f32) = (72.0, 116.0);

#[derive(Debug, Clone, Default)]
pub struct Selection {
    keys: HashSet<String>,
    /// Where a range starts.
    anchor: Option<String>,
    /// Where the keyboard goes on from.
    at: Option<String>,
    /// The keys that are held down right now.
    pub held: Modifiers,
}

impl Selection {
    pub fn has(&self, item: &Item) -> bool {
        self.keys.contains(&item.key)
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.anchor = None;
    }

    /// For another page.
    pub fn forget(&mut self) {
        self.clear();
        self.at = None;
    }

    /// A song that was clicked on its own.
    pub fn start_at(&mut self, item: &Item) {
        self.keys.clear();
        self.anchor = Some(item.key.clone());
        self.at = self.anchor.clone();
    }

    pub fn at(&self) -> Option<&str> {
        self.at.as_deref()
    }

    pub fn point_at(&mut self, key: String) {
        self.at = Some(key);
    }

    /// Picks only this song, or all from the last one that was picked to it.
    pub fn go_to(&mut self, key: &str, range: bool, shown: &[String]) {
        if range {
            let from = self.anchor.take().or_else(|| self.at.clone());
            self.anchor = from.or_else(|| Some(key.to_owned()));
            self.pick(key, true, shown);
        } else {
            self.keys = HashSet::from([key.to_owned()]);
            self.anchor = Some(key.to_owned());
        }
        self.at = Some(key.to_owned());
    }

    /// Adds a song or takes it away, or picks all from the last one to it.
    pub fn pick(&mut self, key: &str, range: bool, shown: &[String]) {
        self.at = Some(key.to_owned());
        let place = |key: &str| shown.iter().position(|shown| shown == key);
        let from = self.anchor.as_deref().filter(|_| range).and_then(place);
        if let Some((from, to)) = from.zip(place(key)) {
            let range = from.min(to)..=from.max(to);
            self.keys = shown[range].iter().cloned().collect();
            return;
        }
        // With what was clicked before, as that is the first one then
        if self.keys.is_empty() && !range {
            self.keys
                .extend(self.anchor.take().filter(|first| first != key));
        }
        self.anchor = Some(key.to_owned());
        if !self.keys.remove(key) {
            self.keys.insert(key.to_owned());
        }
    }

    pub fn pick_all(&mut self, shown: Vec<String>) {
        self.keys = shown.into_iter().collect();
    }
}

impl UiState {
    /// The songs of the open page, in the order they are listed in.
    pub fn shown_songs(&self) -> Vec<&Item> {
        let Some(page) = self.current_page.as_ref() else {
            return Vec::new();
        };
        let header = page.header.as_ref();
        let is_list = matches!(self.route, Route::Browse { .. })
            && header.is_some_and(|header| header.kind.is_collection());
        let mut lists = page.sections.iter();
        let list = lists.find(|section| section.layout == SectionLayout::Tracks);
        if let Some(list) = list.filter(|_| is_list) {
            let view = &self.collection;
            let order = sort_track_indices(&list.items, view.sort, view.dir, &view.filter);
            return order.into_iter().map(|place| &list.items[place]).collect();
        }
        let items = page.sections.iter().flat_map(|section| &section.items);
        items.filter(|item| song_id(item).is_some()).collect()
    }

    pub fn selected_songs(&self) -> Vec<&Item> {
        if self.selection.is_empty() {
            return Vec::new();
        }
        let mut songs = self.shown_songs();
        songs.retain(|item| self.selection.has(item));
        songs
    }

    /// Picks the song while ctrl or shift is held, and otherwise plays it.
    pub fn click_on_song(&self, item: &Item, play: impl FnOnce() -> UiMessage) -> UiMessage {
        let held = self.selection.held;
        if held.command() || held.shift() {
            return UiMessage::PickSong {
                key: item.key.clone(),
                range: held.shift(),
            };
        }
        play()
    }

    /// Whether there is something in front that takes the keys.
    pub fn is_covered(&self) -> bool {
        self.menu.is_some()
            || self.modal.is_some()
            || self.card.is_some()
            || self.command_palette_open
            || self.shortcut_sheet_open
            || self.search.focused
            || self.integrations.recording_hotkey.is_some()
    }
}

/// Lets the keyboard go through a table of songs, as in Electron's `TrackTable.vue`.
pub fn with_keys<'a>(
    state: &'a UiState,
    rows: SongRows<'a, UiMessage>,
    table: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let SongRows {
        count,
        head,
        item,
        play,
    } = rows;
    let known = item.clone();
    let place_of = move |key: &str| (0..count).find(|place| known(*place).key == key);
    let press = move |press, place: usize| {
        let key = || item(place).key.clone();
        match press {
            Press::Go { range } => vec![UiMessage::GoToSong { key: key(), range }],
            Press::Play if item(place).unavailable => Vec::new(),
            Press::Play => {
                let stay = UiMessage::GoToSong {
                    key: key(),
                    range: false,
                };
                vec![play(place), stay]
            }
            Press::All => {
                let keys = (0..count).map(|place| item(place).key.clone());
                vec![UiMessage::PickSongs(keys.collect())]
            }
            Press::Point => vec![UiMessage::PointAtSong(key())],
            Press::Remove | Press::Move { .. } => Vec::new(),
        }
    };
    key_list(
        table,
        Keys {
            count,
            height: TRACK_ROW_HEIGHT,
            head,
            covered: COVERED,
            ring: Ring::List {
                gap: 4.0,
                radius: 8.0,
            },
            color: state.palette.ink,
            is_open: !state.is_covered(),
            at: Box::new(move || place_of(state.selection.at()?)),
            press: Box::new(press),
            scroll: Box::new(|by| UiMessage::ScrollBy(MAIN_SCROLLABLE_ID, by)),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(selection: &Selection) -> Vec<&str> {
        let mut keys: Vec<_> = selection.keys.iter().map(String::as_str).collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn songs_are_picked_one_by_one_and_in_ranges() {
        let shown = ["a", "b", "c", "d", "e"].map(str::to_owned);
        let mut selection = Selection::default();
        selection.pick("b", false, &shown);
        selection.pick("d", false, &shown);
        assert_eq!(picked(&selection), ["b", "d"]);
        selection.pick("b", false, &shown);
        assert_eq!(picked(&selection), ["d"]);

        selection.pick("d", false, &shown);
        selection.pick("d", false, &shown);
        selection.pick("a", true, &shown);
        assert_eq!(picked(&selection), ["a", "b", "c", "d"]);
        // From the same song on
        selection.pick("e", true, &shown);
        assert_eq!(picked(&selection), ["d", "e"]);

        selection.clear();
        selection.pick("c", true, &shown);
        assert_eq!(picked(&selection), ["c"]);
    }

    #[test]
    fn the_song_that_was_clicked_first_counts() {
        let shown = ["a", "b", "c"].map(str::to_owned);
        let mut selection = Selection {
            anchor: Some("a".to_owned()),
            ..Selection::default()
        };
        selection.pick("c", true, &shown);
        assert_eq!(picked(&selection), ["a", "b", "c"]);
    }

    #[test]
    fn the_keyboard_picks_the_song_it_goes_to() {
        let shown = ["a", "b", "c", "d"].map(str::to_owned);
        let mut selection = Selection::default();
        selection.go_to("b", false, &shown);
        selection.go_to("c", false, &shown);
        assert_eq!(picked(&selection), ["c"]);
        selection.go_to("d", true, &shown);
        assert_eq!(picked(&selection), ["c", "d"]);
        // Back over where it started
        selection.go_to("b", true, &shown);
        assert_eq!(picked(&selection), ["b", "c"]);
        assert_eq!(selection.at(), Some("b"));

        // From the one that was clicked
        selection.forget();
        selection.point_at("a".to_owned());
        selection.go_to("b", true, &shown);
        assert_eq!(picked(&selection), ["a", "b"]);
    }
}

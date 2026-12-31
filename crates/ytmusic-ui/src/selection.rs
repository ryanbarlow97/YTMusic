//! Several songs of a list at once, picked with ctrl or shift and a click.

use std::collections::HashSet;

use iced::keyboard::Modifiers;
use ytmusic_core::{Item, Route, SectionLayout};

use crate::state::{UiMessage, UiState};
use crate::widgets::drag::song_id;
use crate::widgets::track_table::sort_track_indices;

#[derive(Debug, Clone, Default)]
pub struct Selection {
    keys: HashSet<String>,
    /// Where a range starts.
    anchor: Option<String>,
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

    /// A song that was clicked on its own.
    pub fn start_at(&mut self, item: &Item) {
        self.keys.clear();
        self.anchor = Some(item.key.clone());
    }

    /// Adds a song or takes it away, or picks all from the last one to it.
    pub fn pick(&mut self, key: &str, range: bool, shown: &[String]) {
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
}

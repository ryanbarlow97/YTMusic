//! What the search box offers below it, as in Electron's `SearchBox.vue`.

use std::borrow::Cow;

use iced::alignment::Vertical;
use iced::widget::{column, container, mouse_area, row, scrollable};
use iced::{Color, Element, Length, Padding, Theme, border, mouse};
use ytmusic_core::{Item, ItemKind, best_thumbnail, fold_search};

use crate::icons;
use crate::menus::MenuAbout;
use crate::state::{UiMessage, UiState};
use crate::theme::{FONT_MEDIUM, Palette};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::icon_button;
use crate::widgets::media::cover;
use crate::widgets::scroll_bar;
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::tip::tip;

const ROW_RADIUS: f32 = 10.0;
const QUERY_HEIGHT: f32 = 38.0;
const ITEM_HEIGHT: f32 = 52.0;
/// The window without this much is the most that the list takes.
const AROUND: f32 = 76.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Suggested<'a> {
    Query {
        words: &'a str,
        /// Searched for before.
        recent: bool,
    },
    Item {
        item: &'a Item,
        /// In the library.
        mine: bool,
    },
}

impl Suggested<'_> {
    pub fn pick(self) -> UiMessage {
        match self {
            Self::Query { words, .. } => UiMessage::SearchPickSuggestion(words.to_owned()),
            Self::Item { item, .. } => UiMessage::SearchPickItem(item.clone()),
        }
    }
}

/// What to offer for what is in the box, from top to bottom.
pub fn suggested(state: &UiState) -> Vec<Suggested<'_>> {
    let search = &state.search;
    if search.input.trim().is_empty() {
        let recent = search.history.iter().map(|words| words.trim());
        let recent = recent.filter(|words| !words.is_empty()).take(8);
        let recent = recent.map(|words| Suggested::Query {
            words,
            recent: true,
        });
        return recent.collect();
    }
    let mine = in_library(state)
        .into_iter()
        .map(|item| Suggested::Item { item, mine: true });
    let found = search.suggestions.iter();
    let queries = found
        .clone()
        .filter(|one| one.item.is_none() && !one.text.trim().is_empty());
    let queries = queries.take(5).map(|one| Suggested::Query {
        words: &one.text,
        recent: false,
    });
    let items = found.filter_map(|one| one.item.as_ref()).take(4);
    let items = items.map(|item| Suggested::Item { item, mine: false });
    mine.chain(queries).chain(items).collect()
}

/// The library answers without asking YouTube, so its matches are there at once.
fn in_library(state: &UiState) -> Vec<&Item> {
    let wanted = fold_search(state.search.input.trim());
    if wanted.chars().count() < 2 {
        return Vec::new();
    }
    let within = format!(" {wanted}");
    let library = &state.sidebar_library;
    let all = library.playlists.iter().chain(&library.albums);
    let (first, later): (Vec<_>, Vec<_>) = all
        .chain(&library.artists)
        .map(|item| (item, fold_search(&item.title)))
        .filter(|(_, title)| title.starts_with(&wanted) || title.contains(&within))
        .partition(|(_, title)| title.starts_with(&wanted));
    let matches = first.into_iter().chain(later);
    matches.take(3).map(|(item, _)| item).collect()
}

/// The rows, or nothing if there are none.
pub fn suggestions(state: &UiState, palette: Palette) -> Option<Element<'_, UiMessage>> {
    let rows = suggested(state);
    if rows.is_empty() {
        return None;
    }
    let chosen = state.search.chosen;
    let rows = rows.into_iter().enumerate().map(|(place, suggested)| {
        let is_chosen = chosen == Some(place);
        let (content, height) = match suggested {
            Suggested::Query { words, recent } => (query(words, recent, palette), QUERY_HEIGHT),
            Suggested::Item { item, mine } => (found(state, item, mine, palette), ITEM_HEIGHT),
        };
        let content = container(content)
            .width(Length::Fill)
            .height(height)
            .align_y(Vertical::Center)
            .padding([0.0, 10.0])
            .style(move |_: &Theme| container::Style {
                background: is_chosen.then(|| palette.ink.scale_alpha(0.13).into()),
                border: border::rounded(ROW_RADIUS),
                ..container::Style::default()
            });
        let area = mouse_area(content)
            .on_press(suggested.pick())
            .on_enter(UiMessage::SearchChoose(Some(place)))
            .interaction(mouse::Interaction::Pointer);
        match suggested {
            Suggested::Item { item, .. } => {
                let menu = MenuAbout::Item(item.clone());
                area.on_right_press(UiMessage::OpenMenu(menu)).into()
            }
            Suggested::Query { .. } => area.into(),
        }
    });
    let list = column(rows).padding(8.0).width(Length::Fill);
    let list = smooth(
        scrollable(list)
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(scroll_bar::beside())
            .style(scroll_bar::style(palette)),
    );
    let most = (state.viewport_h - AROUND).max(180.0);
    Some(container(list).max_height(most).width(Length::Fill).into())
}

fn query(words: &str, recent: bool, palette: Palette) -> Element<'_, UiMessage> {
    let glyph = if recent {
        icons::CLOCK_COUNTER_CLOCKWISE
    } else {
        icons::MAGNIFYING_GLASS
    };
    let glyph = container(glyph.at(16.0, palette.ink3)).center_x(40.0);
    let forget = recent.then(|| {
        let forget = UiMessage::SearchRemoveHistory(words.to_owned());
        let sign = icons::X.size(12.0).into();
        let button = icon_button(sign, 26.0, false, palette, Some(forget));
        tip(button, "Remove from recent searches", palette)
    });
    row![glyph, line(words, 15.0, palette.ink), forget]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .into()
}

fn found<'a>(
    state: &'a UiState,
    item: &'a Item,
    mine: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let is_artist = item.kind == ItemKind::Artist;
    let picture = best_thumbnail(&item.thumbs, 80);
    let picture = cover(picture, 40.0, 8.0, is_artist, &state.images, palette);
    let below = about(item, mine);
    let below = (!below.is_empty()).then(|| line(below, 13.0, palette.ink2));
    let words = column![line(item.title.trim(), 15.0, palette.ink), below];
    row![picture, words.width(Length::Fill)]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .into()
}

fn line<'a>(words: impl Into<Cow<'a, str>>, size: f32, color: Color) -> Element<'a, UiMessage> {
    let words = clip_text(words)
        .size(size)
        .font(FONT_MEDIUM)
        .line_height(1.3)
        .color(color);
    container(words)
        .width(Length::Fill)
        .padding(Padding::ZERO)
        .clip(true)
        .into()
}

/// "Album by Muse, in your library"
fn about(item: &Item, mine: bool) -> String {
    let kind = match item.kind {
        ItemKind::Song => "Song",
        ItemKind::Video => "Video",
        ItemKind::Album => "Album",
        ItemKind::Playlist => "Playlist",
        ItemKind::Artist => "Artist",
        ItemKind::Podcast => "Podcast",
        ItemKind::Episode => "Episode",
        ItemKind::Mood | ItemKind::Other => "",
    };
    let by: String = item.artists.iter().map(|by| by.text.as_str()).collect();
    let separated = item.artists.iter().any(|by| by.text.trim() == "&");
    let by = if separated {
        by
    } else {
        let names = item.artists.iter().map(|by| by.text.trim());
        names.collect::<Vec<_>>().join(", ")
    };
    let mut said = match (kind.is_empty(), by.trim().is_empty()) {
        (false, false) => format!("{kind} by {by}"),
        (false, true) => kind.to_owned(),
        (true, _) => by,
    };
    if mine {
        if !said.is_empty() {
            said.push_str(", ");
        }
        said.push_str("in your library");
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{Link, SearchSuggestion};

    fn playlist(title: &str) -> Item {
        let mut item = crate::menus::tests::item(ItemKind::Playlist);
        item.title = title.to_owned();
        item.artists.clear();
        item
    }

    #[test]
    fn the_library_comes_first() {
        let mut state = UiState::default();
        let titles = ["Quiet rock", "Rock", "Jazz", "Pop rock", "Rocket songs"];
        state.sidebar_library.playlists = titles.map(playlist).to_vec();
        state.search.suggestions = vec![SearchSuggestion {
            text: "rock ballads".to_owned(),
            item: None,
        }];
        state.search.input = "roc".to_owned();
        let titles: Vec<_> = suggested(&state)
            .into_iter()
            .map(|one| match one {
                Suggested::Query { words, .. } => words.to_owned(),
                Suggested::Item { item, .. } => item.title.clone(),
            })
            .collect();
        assert_eq!(
            titles,
            ["Rock", "Rocket songs", "Quiet rock", "rock ballads"]
        );
    }

    #[test]
    fn says_what_an_item_is() {
        let mut item = playlist("Drones");
        item.kind = ItemKind::Album;
        item.artists = vec![Link {
            text: "Muse".to_owned(),
            browse: None,
        }];
        assert_eq!(about(&item, true), "Album by Muse, in your library");
        assert_eq!(about(&item, false), "Album by Muse");
        assert_eq!(about(&playlist("Mix"), true), "Playlist, in your library");
    }
}

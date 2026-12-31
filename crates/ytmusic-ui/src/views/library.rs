//! What the user has saved, as in Electron's `LibraryView.vue`.

use iced::alignment::Vertical;
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Element, Length, Padding, border};
use ytmusic_core::{Item, LibraryTab, Route, fold_search};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_HEADING, FONT_SEMIBOLD, Palette};
use crate::views::collection::{
    COLLECTION_FILTER_INPUT_ID, FILTER_FIELD_HEIGHT, filter_input_style,
};
use crate::views::home_browse::{
    inner_pane_width, page_title, quiet_pill_button_style, render_cards_grid, render_these_tracks,
    sign_in, with_room,
};
use crate::widgets::media::{chips_row, skeleton_rows, skeleton_shelves};
use crate::widgets::tools::tools;
use crate::widgets::track_table::item_matches_filter;

pub fn library_view(state: &UiState, tab: LibraryTab) -> Element<'_, UiMessage> {
    let p = state.palette;
    let title = page_title(state, "Your library");
    let title = container(title).padding(Padding::ZERO.bottom(24.0));
    if !state.account.signed_in {
        let invite = "Sign in to see the playlists, songs and albums you have saved.";
        return with_room(state, column![title, sign_in(invite, p)]);
    }
    let tools = container(library_tools(state, tab)).padding(Padding::ZERO.bottom(28.0));
    with_room(state, column![title, tools, saved(state, tab)])
}

fn library_tools(state: &UiState, tab: LibraryTab) -> Element<'_, UiMessage> {
    let p = state.palette;
    let tabs = LibraryTab::ALL.map(|other| {
        let open = UiMessage::Navigate(Route::Library { tab: other });
        (other.label(), other == tab, open)
    });
    let history = text("Listening history")
        .font(FONT_SEMIBOLD)
        .wrapping(text::Wrapping::None);
    let history = button(container(history).center_y(Length::Fill))
        .height(38.0)
        .padding([0.0, 18.0])
        .style(quiet_pill_button_style(p))
        .on_press(UiMessage::Navigate(Route::History));
    let parts = vec![
        chips_row(tabs, Length::Shrink, p),
        history.into(),
        library_filter(state, tab),
    ];
    tools(parts, 10.0)
}

fn library_filter(state: &UiState, tab: LibraryTab) -> Element<'_, UiMessage> {
    let p = state.palette;
    let hint = format!("Filter {}", tab.label().to_lowercase());
    let field = text_input(&hint, &state.collection.filter)
        .id(COLLECTION_FILTER_INPUT_ID)
        .padding(0.0)
        .style(filter_input_style(p))
        .on_input(UiMessage::CollectionFilterChanged);
    let sign = icons::MAGNIFYING_GLASS.at(16.0, p.ink3);
    container(row![sign, field].spacing(9.0).align_y(Vertical::Center))
        .width(210.0)
        .height(FILTER_FIELD_HEIGHT)
        .align_y(Vertical::Center)
        .padding(Padding::ZERO.left(11.0).right(14.0))
        .style(move |_| container::Style {
            background: Some(p.ink.scale_alpha(0.09).into()),
            border: border::rounded(10.0),
            ..container::Style::default()
        })
        .into()
}

/// YouTube puts a row "Shuffle all" among the songs, which is none of them.
fn leads_somewhere(item: &Item) -> bool {
    item.browse.is_some() || item.video_id.is_some()
}

fn saved(state: &UiState, tab: LibraryTab) -> Element<'_, UiMessage> {
    let p = state.palette;
    let Some(page) = state.current_page.as_ref() else {
        let faint = state.skeleton_palette();
        return match tab {
            LibraryTab::Songs => skeleton_rows(8, faint),
            _ => skeleton_shelves(inner_pane_width(state), faint),
        };
    };
    let filter = state.collection.filter.trim();
    let wanted = fold_search(filter);
    let is_shown = |item: &Item| {
        leads_somewhere(item) && (wanted.is_empty() || item_matches_filter(item, &wanted))
    };
    if tab == LibraryTab::Songs
        && let [songs] = page.sections.as_slice()
    {
        let shown = songs.items.iter().enumerate();
        let shown = shown.filter(|(_, song)| is_shown(song));
        let shown: Vec<usize> = shown.map(|(place, _)| place).collect();
        if !shown.is_empty() {
            return render_these_tracks(state, &songs.items, Some(&shown));
        }
    }
    let items = page.sections.iter().flat_map(|section| &section.items);
    let items: Vec<&Item> = items.filter(|item| is_shown(item)).collect();
    match (items.is_empty(), filter.is_empty()) {
        (false, _) => render_cards_grid(state, &items),
        (true, false) => text(format!("Nothing here matches “{filter}”."))
            .line_height(1.4)
            .color(p.ink2)
            .into(),
        (true, true) => nothing_saved(state, tab),
    }
}

fn nothing_saved(state: &UiState, tab: LibraryTab) -> Element<'_, UiMessage> {
    let p: Palette = state.palette;
    let (title, words) = match tab {
        LibraryTab::Playlists => (
            "No playlists yet",
            "Make one with the plus in the sidebar, or save one you like.",
        ),
        LibraryTab::Songs => (
            "No liked songs yet",
            "Press the heart on a song and it is kept here.",
        ),
        LibraryTab::Albums => (
            "No albums yet",
            "Open an album and save it to keep it here.",
        ),
        LibraryTab::Artists => (
            "No artists yet",
            "Subscribe to artists or save songs and albums by them to see them here.",
        ),
        LibraryTab::Podcasts => (
            "No podcasts yet",
            "Save a podcast and its new episodes are easy to find.",
        ),
    };
    let title = text(title).size(30.0).font(FONT_HEADING).color(p.ink);
    let words = text(words).line_height(1.4).color(p.ink2);
    let explore = button(text("Find something new").font(FONT_SEMIBOLD))
        .padding([9.0, 18.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::Navigate(Route::Explore));
    let explore = container(explore).padding(Padding::ZERO.top(10.0));
    container(column![title, words, explore].spacing(10.0))
        .padding([state.viewport_h * 0.09, 0.0])
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{BrowseTarget, Page, Section, SectionLayout};

    #[test]
    fn every_tab_builds_signed_in_and_out_with_and_without_a_page() {
        let song = Item {
            key: "song".to_owned(),
            title: "Teardrop".to_owned(),
            video_id: Some("abc".to_owned()),
            ..Item::default()
        };
        let shuffle_all = Item {
            title: "Shuffle all".to_owned(),
            ..Item::default()
        };
        let album = Item {
            title: "Mezzanine".to_owned(),
            browse: Some(BrowseTarget {
                id: "MPREb_1".to_owned(),
                params: None,
                kind: None,
            }),
            ..Item::default()
        };
        assert!(leads_somewhere(&song) && leads_somewhere(&album));
        assert!(!leads_somewhere(&shuffle_all));
        let section = |items| Section {
            key: "all".to_owned(),
            title: None,
            strapline: None,
            text: None,
            layout: SectionLayout::Grid,
            items,
            more: None,
            continuation: None,
        };
        let page = |sections| Page {
            sections,
            ..Page::default()
        };
        let pages = [
            None,
            Some(page(Vec::new())),
            Some(page(vec![section(vec![shuffle_all, song.clone(), album])])),
            Some(page(vec![section(vec![song.clone()]), section(vec![song])])),
        ];
        let mut state = UiState::default();
        for dark in [true, false] {
            state.palette = Palette::build(Seed::DEFAULT, dark);
            for signed_in in [true, false] {
                state.account.signed_in = signed_in;
                for page in &pages {
                    state.current_page.clone_from(page);
                    for filter in ["", "tear", "nothing like it"] {
                        filter.clone_into(&mut state.collection.filter);
                        for tab in LibraryTab::ALL {
                            drop(library_view(&state, tab));
                        }
                    }
                }
            }
        }
    }
}

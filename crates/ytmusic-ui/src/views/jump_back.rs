//! What was played last and the rest of the library, at the top of the home page, as in Electron's
//! `JumpBack.vue`.

use chrono::{Local, Timelike};
use iced::alignment::Vertical;
use iced::widget::{button, column, container, hover, mouse_area, row, stack};
use iced::{Element, Length, Padding, Size, Theme, border};
use ytmusic_core::{Item, best_thumbnail, normalize_playlist_id};

use super::home_browse::{
    is_item_current, lights_page, main_pane_width, menu_message, page_title, play_action_for_item,
};
use crate::state::{UiMessage, UiState};
use crate::theme::FONT_SEMIBOLD;
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::cards::{card_grid, play_label};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::play_disc_button;
use crate::widgets::sleeve::{Blank, sleeve};
use crate::widgets::tip::tip;

const MOST: usize = 8;
const HEIGHT: f32 = 72.0;
const RADIUS: f32 = 12.0;
const PLAY: f32 = 42.0;
const GAP: f32 = 12.0;

/// Nothing if the library has less than a row of them.
pub(super) fn jump_back(state: &UiState) -> Option<Element<'_, UiMessage>> {
    let items = items(state);
    if items.len() <= 3 {
        return None;
    }
    let columns = if main_pane_width(state) >= 1100.0 {
        4
    } else {
        2
    };
    let tiles = items.into_iter().map(|item| tile(state, item)).collect();
    let block = column![
        page_title(state, greeting(Local::now().hour())),
        card_grid(tiles, columns, GAP)
    ];
    let block = container(block.spacing(24.0)).padding(Padding::ZERO.bottom(46.0));
    Some(block.into())
}

const fn greeting(hour: u32) -> &'static str {
    match hour {
        0..5 => "Still up",
        5..12 => "Good morning",
        12..18 => "Good afternoon",
        _ => "Good evening",
    }
}

/// What was played last comes first, and the rest of the library fills the space that is left.
fn items(state: &UiState) -> Vec<&Item> {
    let library = &state.sidebar_library;
    let all = || library.playlists.iter().chain(&library.albums);
    let is_it = |item: &Item, id: &str| {
        let browse = item.browse.as_ref().map(|browse| browse.id.as_str());
        let ids = [browse, item.playlist_id.as_deref()];
        let mut ids = ids.into_iter().flatten().map(normalize_playlist_id);
        ids.any(|known| known == normalize_playlist_id(id))
    };
    let lately = state.lately.iter();
    let lately = lately.filter_map(|id| all().find(|item| is_it(item, id)));
    let mut items: Vec<&Item> = Vec::with_capacity(MOST);
    for item in lately.chain(all()) {
        if items.len() == MOST {
            break;
        }
        if !items.iter().any(|known| std::ptr::eq(*known, item)) {
            items.push(item);
        }
    }
    items
}

fn tile<'a>(state: &'a UiState, item: &'a Item) -> Element<'a, UiMessage> {
    let p = state.palette;
    let is_current = is_item_current(state, item);
    let is_playing = is_current && state.is_playing();
    let art = sleeve(
        best_thumbnail(&item.thumbs, 144),
        Size::new(HEIGHT, HEIGHT),
        border::left(RADIUS),
        false,
        &state.images,
        Blank::on(p),
    );
    let name = clip_text(item.title.as_str())
        .size(15.0)
        .font(FONT_SEMIBOLD)
        .line_height(1.25)
        .lines(2)
        .color(if is_current { p.accent } else { p.ink });
    let name = container(name).width(Length::Fill);

    // Its room is left free when it is not to be seen, too
    let has_play = main_pane_width(state) > 620.0;
    let right = 14.0 + if has_play { PLAY + GAP } else { 0.0 };
    let open = item.browse.clone().map(UiMessage::OpenBrowse);
    let hint = open.as_ref().and_then(Hints::hint);
    let tile = button(row![art, name].spacing(GAP).align_y(Vertical::Center))
        .width(Length::Fill)
        .height(HEIGHT)
        .padding(Padding::ZERO.right(right))
        .style(move |_: &Theme, status| {
            let strength = match status {
                button::Status::Hovered | button::Status::Pressed => 0.18,
                _ => 0.09,
            };
            button::Style {
                background: Some(p.ink.scale_alpha(strength).into()),
                border: border::rounded(RADIUS),
                ..button::Style::default()
            }
        })
        .on_press_maybe(open);

    let play = play_action_for_item(item, &[].into(), is_current).filter(|_| has_play);
    let tile: Element<'a, UiMessage> = if let Some(play) = play {
        let disc = play_disc_button(is_playing, PLAY, p, Some(play));
        let disc = container(tip(disc, play_label(item, is_playing), p))
            .align_right(Length::Fill)
            .center_y(HEIGHT)
            .padding(Padding::ZERO.right(14.0));
        if is_current {
            stack![tile, disc].into()
        } else {
            hover(tile, disc)
        }
    } else {
        tile.into()
    };
    let tile = mouse_area(tile).on_right_press(menu_message(item));
    lights_page(item, ahead(tile, hint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{BrowseTarget, ItemKind};

    fn listed(id: &str, kind: ItemKind, list: Option<&str>) -> Item {
        Item {
            title: id.to_owned(),
            kind,
            browse: Some(BrowseTarget {
                id: id.to_owned(),
                params: None,
                kind: Some(kind),
            }),
            playlist_id: list.map(str::to_owned),
            ..Item::default()
        }
    }

    #[test]
    fn the_greeting_follows_the_clock() {
        for (hour, words) in [
            (0, "Still up"),
            (4, "Still up"),
            (5, "Good morning"),
            (11, "Good morning"),
            (12, "Good afternoon"),
            (17, "Good afternoon"),
            (18, "Good evening"),
            (23, "Good evening"),
        ] {
            assert_eq!(greeting(hour), words, "at {hour}");
        }
    }

    #[test]
    fn what_was_played_last_comes_first() {
        let mut state = UiState::default();
        let list = |number: u32| listed(&format!("VLPL{number}"), ItemKind::Playlist, None);
        state.sidebar_library.playlists = (1..=6).map(list).collect();
        let album = |number: u32| {
            let list = format!("OLAK{number}");
            listed(&format!("MPRE{number}"), ItemKind::Album, Some(&list))
        };
        state.sidebar_library.albums = (1..=6).map(album).collect();
        let titles = |state: &UiState| -> Vec<String> {
            items(state).iter().map(|item| item.title.clone()).collect()
        };
        assert_eq!(titles(&state)[..3], ["VLPL1", "VLPL2", "VLPL3"]);

        // An album goes by its list, and what is not in the library is left out
        state.lately = ["OLAK4", "PLgone", "PL5", "PL1"].map(str::to_owned).into();
        let first = [
            "MPRE4", "VLPL5", "VLPL1", "VLPL2", "VLPL3", "VLPL4", "VLPL6", "MPRE1",
        ];
        assert_eq!(titles(&state), first);

        state.sidebar_library.albums.clear();
        state.sidebar_library.playlists.truncate(3);
        assert!(jump_back(&state).is_none());
    }
}

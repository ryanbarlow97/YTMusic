//! Home, Explore, New releases, Charts, Moods and genres and the listening history, and the parts that
//! all pages are made of, as Electron's `BrowseView.vue` and `Sections.vue`.

use std::borrow::Cow;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use iced::alignment::Vertical;
use iced::widget::{Column, Row, button, column, container, hover, mouse_area, row, stack, text};
use iced::{Element, Length, Padding, Size, Theme, border};
use ytmusic_core::{
    Item, ItemKind, LikeStatus, Route, Section, SectionLayout, WatchEndpoint, best_thumbnail,
    light_source, normalize_playlist_id,
};

use crate::icons;
use crate::menus::MenuAbout;
use crate::selection::with_keys;
use crate::shell::{side_panel, sidebar};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::views::jump_back::jump_back;
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::cards::{
    CardActions, card, card_grid, feature_lines, play_label, vertical_feature_card,
};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::play_disc_button;
use crate::widgets::drag::draggable;
use crate::widgets::links::{links, said_below};
use crate::widgets::media::{chips_bar, skeleton_shelves};
use crate::widgets::mood_tile::mood_tile;
use crate::widgets::shelf::{Rail, shelf};
use crate::widgets::sleeve::{Blank, sleeve};
use crate::widgets::tip::tip;
use crate::widgets::track_table::{
    TrackRowActions, TrackRowCallbacks, TrackRowState, TrackTableConfig, small_row, track_table,
};

const PAGE_PAD_TOP: f32 = 28.0;
const PAGE_PAD_BOTTOM: f32 = 132.0;

const DEFAULT_VIEWPORT_WIDTH: f32 = 1380.0;
/// Between two panes, and between the outer ones and the window.
const PANE_GAP: f32 = 10.0;

const SECTION_GAP: f32 = 46.0;
const TILE_GAP: f32 = 12.0;
const HOME_TILE_HEIGHT: f32 = 66.0;
const HOME_TILE_RADIUS: f32 = 12.0;
const HOME_TILE_PLAY: f32 = 38.0;

/// How far a row of cards reaches out in Electron, where it starts with their covers.
pub(crate) const ROW_REACH: f32 = 10.0;
const CARD_BLEED: f32 = 24.0;
const FEATURE_GAP: f32 = 18.0;

pub fn home_browse_view(state: &UiState) -> Element<'_, UiMessage> {
    let p = state.palette;
    let mut content = Column::new().width(Length::Fill);
    if let Some(title) = page_heading(state) {
        let title = container(page_title(state, title)).padding(Padding::ZERO.bottom(24.0));
        content = content.push(title);
    }
    if matches!(state.route, Route::Home) {
        content = content.push(jump_back(state));
    }

    let is_history = matches!(state.route, Route::History);
    if is_history && !state.account.signed_in {
        let invite = "Sign in to see the songs and videos you have listened to.";
        return with_room(state, content.push(sign_in(invite, p)));
    }
    let page = state.current_page.as_ref();
    let chips = page.map_or(&state.kept_chips, |page| &page.chips);
    if !chips.is_empty() {
        let chips = chips_bar(chips, p, |chip| UiMessage::SelectChip(chip.browse.clone()));
        content = content.push(container(chips).padding(Padding::ZERO.bottom(32.0)));
    }
    let parts = match page {
        None => skeleton_shelves(inner_pane_width(state), state.skeleton_palette()),
        Some(page) if is_history => history(state, &page.sections),
        Some(page) => render_sections(state, &page.sections, Form::Home),
    };
    with_room(state, content.push(parts))
}

/// What a page says that needs an account.
pub(crate) fn sign_in(invite: &str, p: Palette) -> Element<'_, UiMessage> {
    let sign_in = button(text("Sign in").font(theme::FONT_SEMIBOLD))
        .padding([9.0, 18.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::OpenSignInModal);
    let invite = text(invite).line_height(1.4).color(p.ink2);
    column![invite, sign_in].spacing(16.0).into()
}

fn history<'a>(state: &'a UiState, days: &'a [Section]) -> Element<'a, UiMessage> {
    let p = state.palette;
    let said = |words: &'a str| text(words).line_height(1.4).color(p.ink2);
    if days.is_empty() {
        return said("No listening history yet.").into();
    }
    let days = days.iter().map(|day| {
        let title = day.title.as_deref().map(|title| {
            text(title)
                .size(20.0)
                .font(theme::FONT_BOLD)
                .line_height(1.4)
                .color(p.ink)
        });
        let songs = if day.items.is_empty() {
            said(day.text.as_deref().unwrap_or_default()).into()
        } else {
            render_track_table(state, &day.items)
        };
        column![].push(title).push(songs).spacing(10.0).into()
    });
    Column::with_children(days)
        .spacing(36.0)
        .width(Length::Fill)
        .into()
}

/// Where the parts of a page are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    /// Songs are tiles, and the first shelf of albums or playlists has large cards.
    Home,
    Page,
    /// In the side panel.
    Narrow,
}

impl Form {
    const fn heading_size(self) -> f32 {
        match self {
            Self::Narrow => 17.0,
            _ => 25.0,
        }
    }

    const fn below_heading(self) -> f32 {
        match self {
            Self::Narrow => 8.0,
            _ => 14.0,
        }
    }

    const fn heading_pad(self) -> f32 {
        match self {
            Self::Narrow => 6.0,
            _ => 0.0,
        }
    }
}

pub(crate) fn render_sections<'a>(
    state: &'a UiState,
    sections: impl IntoIterator<Item = &'a Section> + Clone,
    form: Form,
) -> Element<'a, UiMessage> {
    let is_list = |item: &Item| matches!(item.kind, ItemKind::Playlist | ItemKind::Album);
    let is_lead = |section: &&Section| {
        section.layout == SectionLayout::Cards
            && section.items.len() > 3
            && section.items.iter().all(is_list)
    };
    let mut all = sections.clone().into_iter();
    let lead = all.find(is_lead).filter(|_| form == Form::Home);

    let blocks = sections.into_iter().filter_map(|section| {
        let has_items = !section.items.is_empty();
        match section.layout {
            SectionLayout::Message => Some(message(section, form, state.palette)),
            // Shortcuts to other pages, which the sidebar already has, have no colour
            SectionLayout::Moods => {
                let is_shown = section.items.iter().any(|item| item.colour.is_some());
                is_shown.then(|| moods(state, section, form))
            }
            _ if !has_items => None,
            SectionLayout::Tracks if form == Form::Narrow => Some(few_songs(state, section)),
            SectionLayout::Tracks => Some(songs(state, section, form)),
            SectionLayout::Grid if form != Form::Narrow => Some(grid(state, section, form)),
            _ if lead.is_some_and(|lead| std::ptr::eq(lead, section)) => {
                Some(features(state, section))
            }
            _ => Some(cards(state, section, form)),
        }
    });
    let gap = if form == Form::Narrow {
        30.0
    } else {
        SECTION_GAP
    };
    Column::with_children(blocks)
        .spacing(gap)
        .width(Length::Fill)
        .into()
}

fn page_heading(state: &UiState) -> Option<&str> {
    let of_page = || {
        let header = state.current_page.as_ref()?.header.as_ref()?;
        Some(header.title.trim()).filter(|title| !title.is_empty())
    };
    match &state.route {
        Route::Explore => Some("Explore"),
        Route::NewReleases => Some("New releases"),
        Route::Charts => Some("Charts"),
        Route::Moods => Some("Moods and genres"),
        Route::History => Some("Listening history"),
        // It greets instead, where it has something of one's own
        Route::Home => None,
        _ => of_page(),
    }
}

/// The title at the top of a page.
pub(crate) fn page_title<'a>(
    state: &UiState,
    title: impl text::IntoFragment<'a>,
) -> text::Text<'a, Theme> {
    text(title)
        .size((main_pane_width(state) * 0.045).clamp(32.0, 46.0))
        .font(theme::FONT_TITLE)
        .line_height(1.0)
        .color(state.palette.ink)
        .wrapping(text::Wrapping::WordOrGlyph)
}

pub(crate) fn with_room<'a>(
    state: &UiState,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let pad = page_pad_x(state);
    container(content)
        .width(Length::Fill)
        .padding(Padding {
            top: PAGE_PAD_TOP,
            right: pad,
            bottom: PAGE_PAD_BOTTOM,
            left: pad,
        })
        .into()
}

// YouTube Music shouts its small print. "MORE FROM" belongs in front of the title, the rest under it.

fn is_lead_strap(strap: &str) -> bool {
    let last = strap.split_whitespace().last().unwrap_or_default();
    ["from", "to", "with"]
        .iter()
        .any(|word| last.eq_ignore_ascii_case(word))
}

fn calm(input: &str) -> String {
    let input = input.trim();
    let mut letters = input.chars();
    match letters.next() {
        Some(first) if input == input.to_uppercase() => {
            format!("{first}{}", letters.as_str().to_lowercase())
        }
        _ => input.to_owned(),
    }
}

fn said(words: &Option<String>) -> Option<&str> {
    let words = words.as_deref().map(str::trim);
    words.filter(|words| !words.is_empty())
}

fn title_and_strap(section: &Section) -> (Option<String>, Option<String>) {
    match (said(&section.strapline), said(&section.title)) {
        (Some(strap), Some(title)) if is_lead_strap(strap) => {
            (Some(format!("{} {title}", calm(strap))), None)
        }
        (strap, title) => (title.map(str::to_owned), strap.map(calm)),
    }
}

/// The heading of a shelf, with a way to all that belongs in it.
pub(crate) fn shelf_header<'a>(
    title: impl Into<Cow<'a, str>>,
    strap: Option<String>,
    on_more: Option<UiMessage>,
    form: Form,
    p: Palette,
) -> Element<'a, UiMessage> {
    let title = links(p.ink, p.ink)
        .link(title, on_more.clone())
        .size(form.heading_size())
        .font(theme::FONT_HEADING)
        .line_height(1.15)
        .lines(3)
        .underlined(5.0, 2.0);
    let title = container(title).padding([0.0, form.heading_pad()]);
    let strap = strap.map(|strap| text(strap).line_height(1.4).color(p.ink2));
    let words = column![title].push(strap).spacing(3.0);
    let more = on_more.map(|more| {
        let label = text("Show all")
            .font(theme::FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None);
        button(container(label).center_y(Length::Fill))
            .height(38.0)
            .padding([0.0, 18.0])
            .style(quiet_pill_button_style(p))
            .on_press(more)
    });
    row![words.width(Length::Fill)]
        .push(more)
        .spacing(8.0)
        .align_y(Vertical::Bottom)
        .into()
}

pub(crate) fn quiet_pill_button_style(
    p: Palette,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (wash, ink) = match status {
            button::Status::Active | button::Status::Disabled => (None, p.ink2),
            button::Status::Hovered => (Some(0.09), p.ink),
            button::Status::Pressed => (Some(0.15), p.ink),
        };
        button::Style {
            background: wash.map(|strength| p.ink.scale_alpha(strength).into()),
            text_color: ink,
            border: border::rounded(19.0),
            ..button::Style::default()
        }
    }
}

fn section_heading(section: &Section, form: Form, p: Palette) -> Option<Element<'_, UiMessage>> {
    let (title, strap) = title_and_strap(section);
    let more = section.more.clone().map(UiMessage::OpenBrowse);
    let has_heading = title.is_some() || strap.is_some() || more.is_some();
    has_heading.then(|| shelf_header(title.unwrap_or_default(), strap, more, form, p))
}

/// Puts the title above what does not move sideways.
fn titled<'a>(
    section: &'a Section,
    body: impl Into<Element<'a, UiMessage>>,
    form: Form,
    p: Palette,
) -> Element<'a, UiMessage> {
    let (title, _) = title_and_strap(section);
    let title = title.map(|title| {
        let title = text(title)
            .size(form.heading_size())
            .font(theme::FONT_HEADING)
            .line_height(1.4)
            .color(p.ink);
        container(title).padding([0.0, form.heading_pad()])
    });
    let parts = column![].push(title).push(body);
    parts
        .spacing(form.below_heading())
        .width(Length::Fill)
        .into()
}

fn section_shelf<'a>(
    section: &'a Section,
    parts: Vec<Element<'a, UiMessage>>,
    gap: f32,
    rail: Rail,
    p: Palette,
) -> Element<'a, UiMessage> {
    let heading = section_heading(section, Form::Page, p);
    shelf(&section.key, heading, parts, gap, rail, p)
}

fn songs<'a>(state: &'a UiState, section: &'a Section, form: Form) -> Element<'a, UiMessage> {
    let p = state.palette;
    let songs = playable_context(&section.items);
    let (rows, gap, row_gap) = if form == Form::Home {
        (3, TILE_GAP, TILE_GAP)
    } else {
        (4, 18.0, 2.0)
    };
    let columns = song_columns(state);
    let width = fitting_width(inner_pane_width(state), columns as f32, gap);
    let columns = section.items.chunks(rows).map(|items| {
        let items = items.iter().map(|item| {
            if form == Form::Home {
                home_tile(state, item, &songs)
            } else {
                small_song(state, item, Arc::clone(&songs))
            }
        });
        let column = Column::with_children(items).spacing(row_gap);
        column.width(width).into()
    });
    section_shelf(section, columns.collect(), gap, Rail::PLAIN, p)
}

/// How many columns of songs are seen at once.
fn song_columns(state: &UiState) -> usize {
    match main_pane_width(state) {
        1700.0.. => 4,
        1100.0.. => 3,
        600.0.. => 2,
        _ => 1,
    }
}

fn few_songs<'a>(state: &'a UiState, section: &'a Section) -> Element<'a, UiMessage> {
    let songs = playable_context(&section.items);
    let rows = section.items.iter().take(6);
    let rows = rows.map(|item| small_song(state, item, Arc::clone(&songs)));
    titled(
        section,
        Column::with_children(rows),
        Form::Narrow,
        state.palette,
    )
}

fn small_song<'a>(
    state: &'a UiState,
    item: &'a Item,
    songs: Arc<[Item]>,
) -> Element<'a, UiMessage> {
    let now = TrackRowState::of(state, item);
    let play = move || {
        if now.is_current {
            UiMessage::TogglePlayPause
        } else {
            play_message_for_track(item, Arc::clone(&songs))
        }
    };
    let like = item_video_id(item).map(|id| {
        let wanted = if now.is_liked {
            LikeStatus::Indifferent
        } else {
            LikeStatus::Like
        };
        UiMessage::ToggleLikeVideo(id.to_owned(), wanted)
    });
    let actions = TrackRowActions {
        play: Box::new(play),
        like,
        artist: Rc::new(UiMessage::open_page),
        album: Rc::new(UiMessage::open_page),
        menu: Rc::new(|| menu_message(item)),
    };
    small_row(item, now, &state.images, state.palette, actions)
}

/// Its sleeve lights the page once the pointer is on it.
pub(super) fn lights_page<'a>(
    item: &Item,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    match light_source(&item.thumbs) {
        Some(sleeve) => mouse_area(content)
            .on_enter(UiMessage::LightPage(sleeve))
            .into(),
        None => content.into(),
    }
}

/// As Electron's `Tile.vue`.
fn home_tile<'a>(
    state: &'a UiState,
    item: &'a Item,
    songs: &Arc<[Item]>,
) -> Element<'a, UiMessage> {
    let p = state.palette;
    let is_current = is_item_current(state, item);
    let is_playing = is_current && state.is_playing();
    let play = if is_current {
        UiMessage::TogglePlayPause
    } else {
        play_message_for_track(item, Arc::clone(songs))
    };
    let play = (!item.unavailable).then_some(play);
    let art = sleeve(
        best_thumbnail(&item.thumbs, 132),
        Size::new(HOME_TILE_HEIGHT, HOME_TILE_HEIGHT),
        border::left(HOME_TILE_RADIUS),
        item.kind == ItemKind::Artist,
        &state.images,
        Blank::on(p),
    );

    let title_color = match () {
        () if item.unavailable => p.ink3,
        () if is_current => p.accent,
        () => p.ink,
    };
    let title = clip_text(item.title.as_str())
        .size(15.0)
        .font(theme::FONT_SEMIBOLD)
        .color(title_color);
    let by = links(p.ink2, p.ink)
        .names(said_below(item), UiMessage::open_page)
        .size(13.0);
    let words = column![title, by].width(Length::Fill);

    let right = if is_current {
        HOME_TILE_PLAY + 22.0
    } else {
        14.0
    };
    let tile = row![art, words].spacing(14.0).align_y(Vertical::Center);
    let tile = button(tile)
        .width(Length::Fill)
        .height(HOME_TILE_HEIGHT)
        .padding(Padding::ZERO.right(right))
        .clip(true)
        .style(move |_: &Theme, status| {
            let strength = match status {
                button::Status::Hovered | button::Status::Pressed => 0.16,
                _ => 0.08,
            };
            button::Style {
                background: Some(p.ink.scale_alpha(strength).into()),
                border: border::rounded(HOME_TILE_RADIUS),
                ..button::Style::default()
            }
        })
        .on_press_maybe(play.clone());

    let disc = play_disc_button(is_playing, HOME_TILE_PLAY, p, play);
    let disc = container(tip(disc, play_label(item, is_playing), p))
        .align_right(Length::Fill)
        .center_y(HOME_TILE_HEIGHT)
        .padding(Padding::ZERO.right(12.0));
    let tile = if is_current {
        stack![tile, disc].into()
    } else {
        hover(tile, disc)
    };
    let tile = mouse_area(tile).on_right_press(menu_message(item));
    draggable(lights_page(item, tile), item)
}

/// Large cards.
fn features<'a>(state: &'a UiState, section: &'a Section) -> Element<'a, UiMessage> {
    let p = state.palette;
    let width = feature_card_width(state);
    let lines = feature_lines(&section.items, width);
    let songs = playable_context(&section.items);
    let cards = section.items.iter().map(|item| {
        let is_current = is_item_current(state, item);
        let now = is_current.then(|| state.is_playing());
        let actions = card_actions(item, &songs, is_current);
        let hint = actions.on_open.hint();
        let card = vertical_feature_card(item, width, lines, now, &state.images, p, actions);
        draggable(lights_page(item, ahead(card, hint)), item)
    });
    section_shelf(section, cards.collect(), FEATURE_GAP, Rail::FEATURES, p)
}

/// Lets rows reach out of the page's padding, so that what is in them lines up with the headings.
pub(crate) fn reach_out<'a>(rows: impl Into<Element<'a, UiMessage>>) -> Element<'a, UiMessage> {
    container(rows)
        .width(Length::Fill)
        .padding(Padding::ZERO.left(-ROW_REACH).right(-ROW_REACH))
        .into()
}

pub(crate) fn render_track_table<'a>(
    state: &'a UiState,
    items: &'a [Item],
) -> Element<'a, UiMessage> {
    render_these_tracks(state, items, None)
}

/// Only those of `shown`, if that is given.
pub(crate) fn render_these_tracks<'a>(
    state: &'a UiState,
    items: &'a [Item],
    shown: Option<&[usize]>,
) -> Element<'a, UiMessage> {
    let config = TrackTableConfig::fitting(items.iter(), inner_pane_width(state) + ROW_REACH * 2.0);
    let songs = playable_context(items);

    let callbacks = TrackRowCallbacks::new(
        move |_idx, item| {
            state.click_on_song(item, || {
                if item_video_id(item).is_some_and(|id| state.is_track_current(id)) {
                    UiMessage::TogglePlayPause
                } else {
                    play_message_for_track(item, Arc::clone(&songs))
                }
            })
        },
        move |_idx, item| {
            let vid = item_video_id(item)?;
            let fallback = item.like_status.unwrap_or(LikeStatus::Unknown);
            let current = state.effective_like(vid, fallback);
            let next = if current == LikeStatus::Like {
                LikeStatus::Indifferent
            } else {
                LikeStatus::Like
            };
            Some(UiMessage::ToggleLikeVideo(vid.to_owned(), next))
        },
        |target| UiMessage::OpenBrowse(target.clone()),
        |target| UiMessage::OpenBrowse(target.clone()),
        |_idx, item| UiMessage::OpenSongMenu(item.clone()),
        UiMessage::CollectionSortClicked,
    )
    .with_keys(|rows, table| with_keys(state, rows, table));

    reach_out(track_table(
        items,
        shown,
        config,
        &state.images,
        state.palette,
        move |_idx, item| TrackRowState::of(state, item),
        callbacks,
    ))
}

/// Whether all of them are videos with pictures in their own shape.
fn are_wide<'a>(items: impl IntoIterator<Item = &'a Item>) -> bool {
    let is_wide = |item: &Item| {
        let picture = item.thumbs.last();
        let is_wide = picture.is_some_and(|picture| {
            picture.height > 0 && f64::from(picture.width) > f64::from(picture.height) * 1.5
        });
        item.kind == ItemKind::Video && is_wide
    };
    let mut items = items.into_iter().peekable();
    items.peek().is_some() && items.all(is_wide)
}

fn cards<'a>(state: &'a UiState, section: &'a Section, form: Form) -> Element<'a, UiMessage> {
    let items: Vec<&Item> = section.items.iter().collect();
    let heading = section_heading(section, form, state.palette);
    render_cards_shelf(state, &section.key, heading, &items, form)
}

pub(crate) fn render_cards_shelf<'a>(
    state: &'a UiState,
    of: impl Hash,
    heading: Option<Element<'a, UiMessage>>,
    items: &[&'a Item],
    form: Form,
) -> Element<'a, UiMessage> {
    let is_wide = are_wide(items.iter().copied());
    let (width, rail) = if form == Form::Narrow {
        let fit = if is_wide { 1.3 } else { 2.2 };
        let room = Rail::NARROW.room(side_panel::inner_width(state));
        (fitting_width(room, fit, 0.0), Rail::NARROW)
    } else {
        (shelf_card_width(state, is_wide), Rail::CARDS)
    };
    let songs = playable_context(items.iter().copied());
    let cards = items
        .iter()
        .map(|item| item_card(state, item, width, is_wide, &songs));
    shelf(of, heading, cards.collect(), 0.0, rail, state.palette)
}

fn grid<'a>(state: &'a UiState, section: &'a Section, form: Form) -> Element<'a, UiMessage> {
    let items: Vec<&Item> = section.items.iter().collect();
    let grid = render_cards_grid(state, &items);
    titled(section, grid, form, state.palette)
}

pub(crate) fn render_cards_grid<'a>(
    state: &'a UiState,
    items: &[&'a Item],
) -> Element<'a, UiMessage> {
    let is_wide = are_wide(items.iter().copied());
    let columns = grid_columns(state, is_wide);
    let space = inner_pane_width(state) + CARD_BLEED;
    let width = fitting_width(space, columns as f32, 0.0);
    let songs = playable_context(items.iter().copied());
    let mut cards = items
        .iter()
        .map(|item| item_card(state, item, width, is_wide, &songs));
    let rows = (0..items.len().div_ceil(columns))
        .map(|_| Row::with_children(cards.by_ref().take(columns)).into());
    container(Column::with_children(rows).spacing(TILE_GAP))
        .padding(
            Padding::ZERO
                .left(-CARD_BLEED / 2.0)
                .right(-CARD_BLEED / 2.0),
        )
        .width(Length::Fill)
        .into()
}

fn moods<'a>(state: &'a UiState, section: &'a Section, form: Form) -> Element<'a, UiMessage> {
    let p = state.palette;
    let mut tiles = section.items.iter().filter_map(|item| {
        let open = UiMessage::OpenBrowse(item.browse.clone()?);
        Some(mood_tile(item, p, open))
    });

    if section.more.is_none() || form == Form::Narrow {
        let room = if form == Form::Narrow {
            side_panel::inner_width(state)
        } else {
            inner_pane_width(state)
        };
        let columns = auto_fill(room, 200.0, TILE_GAP);
        let grid = card_grid(tiles.collect(), columns, TILE_GAP);
        return titled(section, grid, form, p);
    }
    let columns = (0..section.items.len().div_ceil(2))
        .map(|_| {
            Column::with_children(tiles.by_ref().take(2))
                .spacing(TILE_GAP)
                .width(210.0)
                .into()
        })
        .collect();
    section_shelf(section, columns, TILE_GAP, Rail::PLAIN, p)
}

/// What there is to read, such as about an artist. It can lead somewhere, like to what was meant.
fn message(section: &Section, form: Form, p: Palette) -> Element<'_, UiMessage> {
    let (title, words) = (said(&section.title), said(&section.text));
    if let Some(target) = section.more.clone() {
        let title = title.map(|title| text(title).size(15.0).font(theme::FONT_SEMIBOLD));
        let words = words.map(|words| text(words).line_height(1.5).color(p.ink2));
        let copy = column![].push(title).push(words).spacing(4.0);
        let line = row![
            icons::INFO.at(17.0, p.ink2),
            copy.width(Length::Fill),
            icons::CARET_RIGHT.at(16.0, p.accent),
        ];
        return button(line.spacing(12.0).align_y(Vertical::Center))
            .width(Length::Fill)
            .padding([14.0, 16.0])
            .style(notice_style(p))
            .on_press(UiMessage::OpenBrowse(target))
            .into();
    }
    let words = words.map(|words| {
        let words = text(words).size(15.0).line_height(1.6).color(p.ink2);
        container(words.wrapping(text::Wrapping::WordOrGlyph)).max_width(700.0)
    });
    let small = said(&section.strapline).map(|strap| {
        let strap = text(strap).line_height(1.4).color(p.ink3);
        container(strap).padding(Padding::ZERO.top(12.0))
    });
    let body = container(column![].push(words).push(small)).padding([0.0, form.heading_pad()]);
    titled(section, body, form, p)
}

fn notice_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let strength = match status {
            button::Status::Hovered => 0.11,
            button::Status::Pressed => 0.16,
            _ => 0.06,
        };
        button::Style {
            background: Some(p.ink.scale_alpha(strength).into()),
            text_color: p.ink,
            border: border::rounded(14.0),
            ..button::Style::default()
        }
    }
}

fn card_actions(item: &Item, songs: &Arc<[Item]>, is_current: bool) -> CardActions<UiMessage> {
    CardActions {
        on_open: open_message_for_item(item, songs, is_current),
        on_play: play_action_for_item(item, songs, is_current),
        on_menu: menu_message(item),
        on_link: UiMessage::open_page,
    }
}

fn item_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    width: f32,
    is_wide: bool,
    songs: &Arc<[Item]>,
) -> Element<'a, UiMessage> {
    let is_current = is_item_current(state, item);
    let now = is_current.then(|| state.is_playing());
    let actions = card_actions(item, songs, is_current);
    let hint = actions.on_open.hint();
    let p = state.palette;
    let card = card(item, width, is_wide, now, &state.images, p, actions);
    draggable(ahead(card, hint), item)
}

pub(crate) fn item_video_id(item: &Item) -> Option<&str> {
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

fn item_playlist_id(item: &Item) -> Option<&str> {
    item.playlist_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            item.play
                .as_ref()
                .and_then(|ep| ep.playlist_id.as_deref())
                .filter(|id| !id.is_empty())
        })
}

pub(crate) fn is_item_current(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item) {
        return state.is_track_current(vid);
    }
    let list = item_playlist_id(item);
    let browse = item.browse.as_ref().map(|browse| browse.id.as_str());
    let track = state.player.track.as_ref();
    let album = track.and_then(|track| track.album.as_ref()?.browse.as_ref());
    let is_its_album = item.kind == ItemKind::Album
        && album.is_some_and(|album| Some(album.id.as_str()) == browse);
    let Some(playing) = state.player.playlist_id.as_deref() else {
        return is_its_album;
    };
    let playing = normalize_playlist_id(playing);
    let mut ids = [list, browse].into_iter().flatten();
    // Not every album says which list it is
    ids.any(|id| normalize_playlist_id(id) == playing)
        || is_its_album && list.is_none() && playing.starts_with("OLAK")
}

fn playable_context<'a>(items: impl IntoIterator<Item = &'a Item>) -> Arc<[Item]> {
    let can_play = |item: &&Item| {
        !item.unavailable && (item.kind.is_playable_track() || item.video_id.is_some())
    };
    items.into_iter().filter(can_play).cloned().collect()
}

fn play_message_for_track(item: &Item, songs: Arc<[Item]>) -> UiMessage {
    if item.unavailable {
        return UiMessage::Noop;
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        return UiMessage::PlayItem {
            item: item.clone(),
            context_items: songs,
            playlist_id: item_playlist_id(item).map(str::to_owned),
        };
    }
    if let Some(ep) = item.play.as_ref() {
        return UiMessage::PlayWatchEndpoint(ep.clone());
    }
    if let Some(target) = item.browse.as_ref() {
        return UiMessage::OpenBrowse(target.clone());
    }
    UiMessage::Noop
}

pub(crate) fn play_action_for_item(
    item: &Item,
    songs: &Arc<[Item]>,
    is_current: bool,
) -> Option<UiMessage> {
    if item.unavailable {
        return None;
    }
    if is_current {
        return Some(UiMessage::TogglePlayPause);
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        return Some(play_message_for_track(item, Arc::clone(songs)).watching(false));
    }
    if let Some(ep) = item.play.as_ref().or(item.shuffle.as_ref()) {
        return Some(UiMessage::PlayWatchEndpoint(ep.clone()));
    }
    if let Some(ep) = item.radio.as_ref() {
        return Some(UiMessage::StartRadio(ep.clone()));
    }
    let browse = item.browse.as_ref().map(|browse| browse.id.as_str());
    let list = item_playlist_id(item).or(browse.filter(|id| id.starts_with("VL")))?;
    Some(UiMessage::PlayWatchEndpoint(WatchEndpoint {
        video_id: None,
        playlist_id: Some(normalize_playlist_id(list).to_owned()),
        params: None,
        index: None,
    }))
}

pub(crate) fn open_message_for_item(
    item: &Item,
    songs: &Arc<[Item]>,
    is_current: bool,
) -> UiMessage {
    if let Some(target) = item.browse.as_ref() {
        return UiMessage::OpenBrowse(target.clone());
    }
    if item.unavailable {
        return UiMessage::Noop;
    }
    if is_current && item.kind != ItemKind::Video {
        return UiMessage::TogglePlayPause;
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        return play_message_for_track(item, Arc::clone(songs)).watching(true);
    }
    if let Some(ep) = item.play.as_ref() {
        return UiMessage::PlayWatchEndpoint(ep.clone());
    }
    UiMessage::Noop
}

pub(super) fn menu_message(item: &Item) -> UiMessage {
    UiMessage::OpenMenu(MenuAbout::Item(item.clone()))
}

pub(crate) fn main_pane_width(state: &UiState) -> f32 {
    let viewport = if state.viewport_w.is_finite() && state.viewport_w > 0.0 {
        state.viewport_w
    } else {
        DEFAULT_VIEWPORT_WIDTH
    };
    let sidebar = sidebar::current_width(state) + PANE_GAP;
    let panel = if state.config.appearance.panel_open && !state.is_narrow() {
        side_panel::current_width(state) + PANE_GAP
    } else {
        0.0
    };

    (viewport - 2.0 * PANE_GAP - sidebar - panel).max(320.0)
}

/// Responsive horizontal page padding matching Electron's `--pad: clamp(18px, 3cqw, 36px)`.
pub(crate) fn page_pad_x(state: &UiState) -> f32 {
    (main_pane_width(state) * 0.03).clamp(18.0, 36.0).round()
}

pub(crate) fn inner_pane_width(state: &UiState) -> f32 {
    (main_pane_width(state) - page_pad_x(state) * 2.0).max(280.0)
}

/// As many cards as Electron shows at this width, and none of them cut off.
fn shelf_card_width(state: &UiState, wide: bool) -> f32 {
    let pane_w = main_pane_width(state);
    let fit = |steps: [f32; 6]| {
        let step = [600.0, 860.0, 1100.0, 1400.0, 1700.0]
            .iter()
            .filter(|from| pane_w >= **from)
            .count();
        steps[step]
    };
    let fit = if wide {
        fit([1.5, 2.0, 3.0, 4.0, 5.0, 6.0])
    } else {
        fit([3.0, 4.0, 5.0, 6.0, 7.0, 9.0])
    };
    fitting_width(Rail::CARDS.room(inner_pane_width(state)), fit, 0.0)
}

fn feature_card_width(state: &UiState) -> f32 {
    let fit = match main_pane_width(state) {
        1700.0.. => 6.0,
        1400.0.. => 5.0,
        860.0.. => 4.0,
        600.0.. => 3.0,
        _ => 2.0,
    };
    fitting_width(inner_pane_width(state), fit, FEATURE_GAP)
}

/// How wide each of `fit` cards in a row is.
fn fitting_width(space: f32, fit: f32, spacing: f32) -> f32 {
    ((space - (fit.ceil() - 1.0) * spacing) / fit).floor()
}

/// The columns of `repeat(auto-fill, minmax(least, 1fr))`.
fn auto_fill(space: f32, least: f32, gap: f32) -> usize {
    ((space + gap) / (least + gap)).floor().max(1.0) as usize
}

fn grid_columns(state: &UiState, is_wide: bool) -> usize {
    let least = if is_wide { 280.0 } else { 190.0 };
    auto_fill(inner_pane_width(state) + CARD_BLEED, least, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{BrowseTarget, Chip, Header, Link, Page, PinnedItem, Thumbnail};

    fn sample_track(idx: usize) -> Item {
        Item {
            key: format!("track:{idx}"),
            kind: ItemKind::Song,
            title: format!("Track {idx}"),
            artists: vec![Link {
                text: "Artist Name".to_owned(),
                browse: Some(BrowseTarget {
                    id: "UCartist1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Sample Album".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_album1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            duration: Some("3:24".to_owned()),
            plays: Some("12M plays".to_owned()),
            explicit: idx % 3 == 0,
            video_id: Some(format!("vid_{idx}")),
            playlist_id: Some("PL_test".to_owned()),
            play: Some(WatchEndpoint {
                video_id: Some(format!("vid_{idx}")),
                playlist_id: Some("PL_test".to_owned()),
                params: None,
                index: Some(idx),
            }),
            like_status: Some(LikeStatus::Indifferent),
            ..Item::default()
        }
    }

    fn sample_album(idx: usize) -> Item {
        Item {
            key: format!("album:{idx}"),
            kind: ItemKind::Album,
            title: format!("Album {idx}"),
            artists: vec![Link {
                text: "Artist Name".to_owned(),
                browse: None,
            }],
            playlist_id: Some(format!("OLAK5uy_{idx}")),
            play: Some(WatchEndpoint {
                video_id: None,
                playlist_id: Some(format!("OLAK5uy_{idx}")),
                params: None,
                index: None,
            }),
            browse: Some(BrowseTarget {
                id: format!("MPREb_{idx}"),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            ..Item::default()
        }
    }

    fn sample_mood(idx: usize, title: &str) -> Item {
        Item {
            key: format!("mood:{idx}"),
            kind: ItemKind::Mood,
            title: title.to_owned(),
            browse: Some(BrowseTarget {
                id: "FEmusic_moods_and_genres_category".to_owned(),
                params: Some(format!("mood_{idx}")),
                kind: Some(ItemKind::Mood),
            }),
            ..Item::default()
        }
    }

    fn sample_full_page() -> Page {
        let quick_tracks: Vec<Item> = (0..16).map(sample_track).collect();
        let chart_tracks: Vec<Item> = (100..105).map(sample_track).collect();
        let albums: Vec<Item> = (0..6).map(sample_album).collect();
        let moods = vec![
            sample_mood(0, "Chill"),
            sample_mood(1, "Focus"),
            sample_mood(2, "Workout"),
            sample_mood(3, "Commute"),
        ];
        let feature_items = vec![sample_album(99), sample_track(200), sample_track(201)];

        Page {
            header: None,
            chips: vec![
                Chip {
                    text: "Energize".to_owned(),
                    selected: true,
                    browse: BrowseTarget {
                        id: "FEmusic_home".to_owned(),
                        params: Some("energize".to_owned()),
                        kind: None,
                    },
                },
                Chip {
                    text: "Focus".to_owned(),
                    selected: false,
                    browse: BrowseTarget {
                        id: "FEmusic_home".to_owned(),
                        params: Some("focus".to_owned()),
                        kind: None,
                    },
                },
            ],
            sections: vec![
                Section {
                    key: "quick_picks".to_owned(),
                    title: Some("Quick picks".to_owned()),
                    strapline: Some("Start radio from a song".to_owned()),
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: quick_tracks,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "featured".to_owned(),
                    title: Some("Top result".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Feature,
                    items: feature_items,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "albums_shelf".to_owned(),
                    title: Some("New albums & singles".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Cards,
                    items: albums.clone(),
                    more: Some(BrowseTarget {
                        id: "FEmusic_new_releases_albums".to_owned(),
                        params: None,
                        kind: None,
                    }),
                    continuation: None,
                },
                Section {
                    key: "albums_grid".to_owned(),
                    title: Some("Recommended".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Grid,
                    items: albums,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "moods".to_owned(),
                    title: Some("Moods & genres".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Moods,
                    items: moods,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "top_songs".to_owned(),
                    title: Some("Top songs".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: chart_tracks,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "notice".to_owned(),
                    title: Some("About".to_owned()),
                    strapline: None,
                    text: Some("Curated picks based on your recent listening.".to_owned()),
                    layout: SectionLayout::Message,
                    items: Vec::new(),
                    more: None,
                    continuation: None,
                },
            ],
            continuation: Some("cont_token_1".to_owned()),
        }
    }

    #[test]
    fn page_headings_match_all_browse_routes() {
        let mut state = UiState {
            route: Route::Home,
            ..UiState::default()
        };
        assert_eq!(page_heading(&state), None);

        state.route = Route::Explore;
        assert_eq!(page_heading(&state), Some("Explore"));

        state.route = Route::NewReleases;
        assert_eq!(page_heading(&state), Some("New releases"));

        state.route = Route::Charts;
        assert_eq!(page_heading(&state), Some("Charts"));

        state.route = Route::Moods;
        assert_eq!(page_heading(&state), Some("Moods and genres"));

        state.route = Route::History;
        assert_eq!(page_heading(&state), Some("Listening history"));

        state.route = Route::Browse {
            target: BrowseTarget {
                id: "FEmusic_moods_and_genres_category".to_owned(),
                params: None,
                kind: Some(ItemKind::Mood),
            },
        };
        state.current_page = Some(Page {
            header: Some(Header {
                kind: ItemKind::Mood,
                title: "Focus".to_owned(),
                subtitle: None,
                description: None,
                by: Vec::new(),
                by_thumbs: Vec::new(),
                facts: Vec::new(),
                thumbs: Vec::new(),
                playlist_id: None,
                play: None,
                shuffle: None,
                radio: None,
                editable: false,
                saved: None,
                channel: None,
            }),
            chips: Vec::new(),
            sections: Vec::new(),
            continuation: None,
        });
        assert_eq!(page_heading(&state), Some("Focus"));
    }

    #[test]
    fn responsive_column_counts_respect_clamps() {
        let mut state = UiState::default();

        // Default 1380 - 280 - 348 - 40 = 712
        assert_eq!(main_pane_width(&state), 712.0);
        assert_eq!(grid_columns(&state, false), 3);

        // Panel closed: 1412 - 280 - 30 = 1102
        state.viewport_w = 1412.0;
        state.config.appearance.panel_open = false;
        assert_eq!(main_pane_width(&state), 1102.0);
        assert_eq!(grid_columns(&state, false), 5);

        // In a narrow window the sidebar is slim and the panel is not there
        state.viewport_w = 720.0;
        state.config.appearance.panel_open = true;
        let slim = crate::shell::sidebar::current_width(&state);
        assert_eq!(main_pane_width(&state), 720.0 - 30.0 - slim);
        assert_eq!(grid_columns(&state, false), 3);

        // Defensive NaN handling
        state.viewport_w = f32::NAN;
        assert!((2..=7).contains(&grid_columns(&state, false)));
    }

    #[test]
    fn small_print_is_calm_and_leads_the_title_where_it_belongs() {
        let said = |section: &Section| {
            let (title, strap) = title_and_strap(section);
            (title.unwrap_or_default(), strap.unwrap_or_default())
        };
        let lead = Section {
            key: "s1".to_owned(),
            title: Some("Daft Punk".to_owned()),
            strapline: Some("MORE FROM".to_owned()),
            text: None,
            layout: SectionLayout::Cards,
            items: Vec::new(),
            more: None,
            continuation: None,
        };
        assert_eq!(said(&lead), ("More from Daft Punk".into(), String::new()));

        let sub = Section {
            key: "s2".to_owned(),
            title: Some("Quick picks".to_owned()),
            strapline: Some("START RADIO FROM A SONG".to_owned()),
            text: None,
            layout: SectionLayout::Tracks,
            items: Vec::new(),
            more: None,
            continuation: None,
        };
        let words = ("Quick picks".into(), "Start radio from a song".into());
        assert_eq!(said(&sub), words);
    }

    #[test]
    fn play_action_for_playlist_cards_uses_playlist_and_vl_browse_fallbacks() {
        let vl_playlist = Item {
            key: "pl:1".to_owned(),
            kind: ItemKind::Playlist,
            title: "Late Night Synth".to_owned(),
            thumbs: vec![Thumbnail {
                url: "https://example.invalid/pl.jpg".to_owned(),
                width: 226,
                height: 226,
            }],
            browse: Some(BrowseTarget {
                id: "VLPL_synth".to_owned(),
                params: None,
                kind: Some(ItemKind::Playlist),
            }),
            ..Item::default()
        };

        assert!(matches!(
            play_action_for_item(&vl_playlist, &Arc::default(), false),
            Some(UiMessage::PlayWatchEndpoint(ep)) if ep.playlist_id.as_deref() == Some("PL_synth")
        ));
    }

    #[test]
    fn only_videos_with_wide_pictures_are_wide() {
        let mut wide_video = sample_track(1);
        wide_video.kind = ItemKind::Video;
        wide_video.thumbs = vec![Thumbnail {
            url: "https://example.invalid/vid.jpg".to_owned(),
            width: 544,
            height: 306,
        }];

        let mut square_video = wide_video.clone();
        square_video.thumbs = vec![Thumbnail {
            url: "https://example.invalid/sq.jpg".to_owned(),
            width: 544,
            height: 544,
        }];

        let mut zero_height_video = wide_video.clone();
        zero_height_video.thumbs = vec![Thumbnail {
            url: "https://example.invalid/zero.jpg".to_owned(),
            width: 544,
            height: 0,
        }];

        let mut wide_playlist = sample_album(1);
        wide_playlist.kind = ItemKind::Playlist;
        wide_playlist.thumbs = wide_video.thumbs.clone();

        let mut wide_song = sample_track(2);
        wide_song.kind = ItemKind::Song;
        wide_song.thumbs = wide_video.thumbs.clone();

        assert!(!are_wide(&[]));
        assert!(are_wide(&[wide_video.clone()]));
        assert!(!are_wide(&[square_video]));
        assert!(!are_wide(&[zero_height_video]));
        assert!(!are_wide(&[wide_playlist]));
        assert!(!are_wide(&[wide_song]));
        assert!(!are_wide(&[wide_video, sample_album(2)]));
    }

    #[test]
    fn card_and_feature_widths_stay_balanced_across_viewports() {
        let mut state = UiState::default();
        for (viewport_w, panel_open) in [
            (1380.0, true),
            (1380.0, false),
            (1920.0, false),
            (1080.0, true),
        ] {
            state.viewport_w = viewport_w;
            state.config.appearance.panel_open = panel_open;

            // The cards that Electron shows at this width take up the whole shelf
            let inner = inner_pane_width(&state);
            let room = Rail::CARDS.room(inner);
            for (space, width, spacing, least, whole) in [
                (room, shelf_card_width(&state, false), 0.0, 130.0, true),
                // One and a half of them where it is narrow, so it shows that there are more
                (
                    room,
                    shelf_card_width(&state, true),
                    0.0,
                    200.0,
                    room > 560.0,
                ),
                (inner, feature_card_width(&state), FEATURE_GAP, 170.0, true),
            ] {
                let fit = ((space + spacing) / (width + spacing)).floor();
                let left = space - fit * width - (fit - 1.0) * spacing;
                assert!(width >= least, "{width} at {viewport_w}");
                assert!(
                    !whole || (0.0..fit).contains(&left),
                    "{left} left at {viewport_w}"
                );
            }
        }
    }

    #[test]
    fn home_browse_view_builds_across_states_routes_and_palettes() {
        let page = sample_full_page();

        for dark in [true, false] {
            let palette = Palette::build(Seed::DEFAULT, dark);

            // Offline state
            let mut offline = UiState {
                palette,
                ..UiState::default()
            };
            offline.config.downloads.offline_mode = true;
            let _ = home_browse_view(&offline);

            // Loading skeleton state
            let loading = UiState {
                palette,
                page_loading: true,
                ..UiState::default()
            };
            let _ = home_browse_view(&loading);

            // Error state
            let err_state = UiState {
                palette,
                page_error: Some("Network request timed out".to_owned()),
                ..UiState::default()
            };
            let _ = home_browse_view(&err_state);

            // Full loaded pages across all browse routes + JumpBack populated
            for route in [
                Route::Home,
                Route::Explore,
                Route::NewReleases,
                Route::Charts,
                Route::Moods,
                Route::History,
            ] {
                let mut loaded = UiState {
                    route,
                    palette,
                    current_page: Some(page.clone()),
                    ..UiState::default()
                };
                loaded.account.signed_in = true;
                loaded.pins = (0..4)
                    .map(|idx| PinnedItem {
                        id: format!("VLPL_{idx}"),
                        kind: ItemKind::Playlist,
                        title: format!("Pinned Mix {idx}"),
                        subtitle: "Playlist".to_owned(),
                        thumb: None,
                        browse: BrowseTarget {
                            id: format!("VLPL_{idx}"),
                            params: None,
                            kind: Some(ItemKind::Playlist),
                        },
                        playlist_id: Some(format!("PL_{idx}")),
                    })
                    .collect();
                let _ = home_browse_view(&loaded);

                // Also verify unfiltered Home layout
                if let Some(pg) = loaded.current_page.as_mut() {
                    for chip in &mut pg.chips {
                        chip.selected = false;
                    }
                }
                let _ = home_browse_view(&loaded);

                loaded.collection.loading_more = true;
                let _ = home_browse_view(&loaded);
            }

            // Direct render_sections reuse (Artist / Search / Library mode)
            let reuse_state = UiState {
                palette,
                ..UiState::default()
            };
            for form in [Form::Home, Form::Page, Form::Narrow] {
                let _ = render_sections(&reuse_state, &page.sections, form);
            }
        }
    }
}

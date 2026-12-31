//! Library view for `ytmusic-ui`.
//!
//! Renders an open borderless Library canvas matching Electron's
//! `LibraryView.vue`: `34px` ExtraBold `"Your library"` header with a crisp
//! `38px` `"+ New playlist"` primary button when signed in, `36px` borderless
//! pill tabs across [`LibraryTab::ALL`] alongside a quiet `"Listening history"`
//! pill, a strict open-canvas signed-out gate, subtle borderless offline
//! fallbacks, exact `minmax(190px, 1fr)` (`12px` vertical / `0px` horizontal)
//! card grid spacing, unified track tables for Songs, `"Load more"` pagination,
//! and `132px` bottom clearance above `PlayerDock`.

use std::sync::Arc;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Theme};
use ytmusic_core::{
    Item, ItemKind, LibraryTab, Page, Route, SectionLayout, WatchEndpoint, fold_search,
    normalize_playlist_id,
};

use crate::icons;
use crate::menus::MenuAbout;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_HEADING, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::views::collection::{
    COLLECTION_FILTER_INPUT_ID, FILTER_FIELD_HEIGHT, filter_input_style,
};
use crate::views::home_browse::{
    main_pane_width, page_title, render_sections, render_these_tracks,
};
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::cards::{CardActions, card};
use crate::widgets::drag::draggable;
use crate::widgets::media::{chips_bar, empty_state, skeleton_cards, skeleton_rows};
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::track_table::{SortDir, TrackSort, item_matches_filter, sort_track_indices};

const PAGE_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 132.0,
    left: 32.0,
};

/// Renders the Library page for `active_tab`.
///
/// - Header row shows `"Your library"` alongside a right-aligned `"+ New playlist"`
///   button emitting [`UiMessage::OpenCreatePlaylistModal`] when signed in.
/// - Toolbar renders [`LibraryTab::ALL`] borderless pills emitting
///   [`UiMessage::Navigate`] with `Route::Library { tab }`, plus a quiet
///   `"Listening history"` shortcut.
/// - When `!state.account.signed_in`, always renders the signed-out invitation
///   first and never displays API errors.
/// - When signed in and offline with no cached page, renders a friendly
///   offline banner linking to Downloads.
/// - Otherwise renders optional filter chips, exact `LibraryView.vue` card grids
///   (or unified `track_table` for Songs), and a `"Load more"` continuation button.
pub fn library_view<'a>(state: &'a UiState, active_tab: LibraryTab) -> Element<'a, UiMessage> {
    let p = state.palette;
    let offline = state.config.downloads.offline_mode;

    let mut content: Column<'a, UiMessage> = Column::new().spacing(24.0).width(Length::Fill);

    content = content.push(header_row(state, p));
    content = content.push(library_tab_bar(state, active_tab, p));

    // Signed-out gate takes strict precedence over page errors, loading state,
    // and offline notices so signed-out users never see raw API errors.
    if !state.account.signed_in {
        content = content.push(signed_out_invite(p));
    } else if offline && state.current_page.is_none() {
        content = content.push(offline_full_banner(p));
    } else if let Some(page) = state.current_page.as_ref() {
        if offline {
            content = content.push(offline_compact_banner(
                "Offline mode — showing cached library items.",
                p,
            ));
        }

        if let Some(err) = state
            .page_error
            .as_deref()
            .map(str::trim)
            .filter(|msg| !msg.is_empty())
        {
            content = content.push(inline_error_banner(err, p));
        }

        if !page.chips.is_empty() {
            content = content.push(chips_bar(&page.chips, p, |_idx, chip| {
                UiMessage::SelectChip(chip.browse.clone())
            }));
        }

        if page.sections.is_empty() {
            if state.page_loading {
                content = content.push(library_loading_skeleton(
                    active_tab,
                    state.skeleton_palette(),
                ));
            } else {
                content = content.push(tab_empty_state(active_tab, p));
            }
        } else {
            content = content.push(render_library_content(state, page, active_tab, p));
        }

        if page.continuation.is_some() {
            let loading_more = state.collection.loading_more || state.page_loading;
            content = content.push(load_more_footer(loading_more, offline, p));
        }
    } else if state.page_loading {
        content = content.push(library_loading_skeleton(
            active_tab,
            state.skeleton_palette(),
        ));
    } else if let Some(err) = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|msg| !msg.is_empty())
    {
        content = content.push(empty_state(
            icons::WARNING_CIRCLE.fill().at(26.0, p.danger),
            "Couldn't load your Library",
            err,
            Some(retry_button(p)),
            p,
        ));
    } else {
        content = content.push(tab_empty_state(active_tab, p));
    }

    let body = container(content).width(Length::Fill).padding(PAGE_PADDING);

    scrollable(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .scroller_width(6.0)
                .margin(2.0),
        ))
        .style(theme::subtle_scrollable_style(p))
        .into()
}

// ---------------------------------------------------------------------------
// Header & Borderless Tab Pills
// ---------------------------------------------------------------------------

fn header_row<'a>(state: &UiState, p: Palette) -> Element<'a, UiMessage> {
    let headline = page_title(state, "Your library");

    let mut header: Row<'a, UiMessage> = Row::new()
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(headline)
        .push(space().width(Length::Fill));

    if state.account.signed_in {
        header = header.push(new_playlist_button(p));
    }

    header.into()
}

fn new_playlist_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        container(
            row![
                icons::PLUS.at(15.0, p.well),
                text("New playlist")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::OpenCreatePlaylistModal(Vec::new()))
    .into()
}

fn library_tab_bar(state: &UiState, active_tab: LibraryTab, p: Palette) -> Element<'_, UiMessage> {
    let mut strip: Row<'_, UiMessage> = Row::with_capacity(LibraryTab::ALL.len() + 1)
        .spacing(8.0)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 2.0,
            right: 2.0,
            bottom: 6.0,
            left: 2.0,
        });

    for tab in LibraryTab::ALL {
        let selected = tab == active_tab;
        let label = container(
            text(tab.label())
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center);

        let pill = button(label)
            .height(Length::Fixed(36.0))
            .padding(Padding::from([0.0_f32, 15.0_f32]))
            .style(theme::pill_button_style(p, selected))
            .on_press(UiMessage::Navigate(Route::Library { tab }));

        strip = strip.push(pill);
    }

    let history_btn = button(
        container(
            text("Listening history")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding(Padding::from([0.0_f32, 14.0_f32]))
    .style(quiet_pill_button_style(p))
    .on_press(UiMessage::Navigate(Route::History));

    strip = strip.push(container(history_btn).padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 2.0,
    }));

    let strip = smooth(
        scrollable(strip)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .width(4.0)
                    .scroller_width(4.0)
                    .margin(0.0),
            ))
            .width(Length::Fill)
            .style(theme::subtle_scrollable_style(p)),
    );
    if !state.account.signed_in {
        return strip;
    }
    row![strip, library_filter(state, active_tab, p)]
        .spacing(16.0)
        .align_y(Alignment::Center)
        .into()
}

fn library_filter(state: &UiState, tab: LibraryTab, p: Palette) -> Element<'_, UiMessage> {
    let hint = format!("Filter {}", tab.label().to_lowercase());
    let field = text_input(&hint, &state.collection.filter)
        .id(COLLECTION_FILTER_INPUT_ID)
        .padding(0.0)
        .size(14.0)
        .style(filter_input_style(p))
        .on_input(UiMessage::CollectionFilterChanged);
    let sign = icons::MAGNIFYING_GLASS.at(16.0, p.ink2);
    container(row![sign, field].spacing(8.0).align_y(Alignment::Center))
        .width(200.0)
        .height(FILTER_FIELD_HEIGHT)
        .align_y(Vertical::Center)
        .padding([0.0, 14.0])
        .style(move |_| container::Style {
            background: Some(p.ink.scale_alpha(0.09).into()),
            border: iced::border::rounded(FILTER_FIELD_HEIGHT / 2.0),
            ..container::Style::default()
        })
        .into()
}

fn no_match(filter: &str, p: Palette) -> Element<'_, UiMessage> {
    let words = format!("Nothing here matches “{}”.", filter.trim());
    container(text(words).size(14.0).color(p.ink2))
        .padding([24.0, 0.0])
        .into()
}

// ---------------------------------------------------------------------------
// Library Content (Exact LibraryView.vue Card Grid & Songs Table)
// ---------------------------------------------------------------------------

fn render_library_content<'a>(
    state: &'a UiState,
    page: &'a Page,
    active_tab: LibraryTab,
    p: Palette,
) -> Element<'a, UiMessage> {
    let filter = state.collection.filter.trim();
    if active_tab == LibraryTab::Songs {
        if let [songs] = page.sections.as_slice() {
            let shown = sort_track_indices(&songs.items, TrackSort::Default, SortDir::Asc, filter);
            if shown.is_empty() {
                return no_match(filter, p);
            }
            return render_these_tracks(state, &songs.items, Some(&shown));
        }
        return render_sections(state, &page.sections, false);
    }

    let uniform_cards = page.sections.iter().all(|sec| {
        matches!(
            sec.layout,
            SectionLayout::Grid | SectionLayout::Cards | SectionLayout::Tracks
        )
    });
    let titled_sections = page
        .sections
        .iter()
        .filter(|sec| {
            sec.title
                .as_deref()
                .map(str::trim)
                .is_some_and(|t| !t.is_empty())
        })
        .count();

    if (!uniform_cards || titled_sections > 1) && filter.is_empty() {
        return render_sections(state, &page.sections, false);
    }

    let items: Vec<&'a Item> = page
        .sections
        .iter()
        .flat_map(|sec| sec.items.iter())
        .filter(|item| item.browse.is_some() || item.video_id.is_some())
        .filter(|item| filter.is_empty() || item_matches_filter(item, &fold_search(filter)))
        .collect();

    if items.is_empty() && !filter.is_empty() {
        return no_match(filter, p);
    }
    if items.is_empty() {
        return tab_empty_state(active_tab, p);
    }

    let content_w = effective_library_width(state);
    // Matches LibraryView.vue: repeat(auto-fill, minmax(190px, 1fr)), gap: 12px 0
    // (card() provides 12px internal padding on each side = 24px visual gutter).
    const COL_GAP: f32 = 0.0;
    const ROW_GAP: f32 = 12.0;
    let cols = ((content_w / 190.0).floor() as usize).clamp(2, 7);
    let card_w = ((content_w - (cols.saturating_sub(1) as f32) * COL_GAP) / (cols as f32))
        .clamp(156.0, 212.0)
        .floor();

    let fallback_pl = page
        .header
        .as_ref()
        .and_then(|h| h.playlist_id.as_deref())
        .filter(|id| !id.is_empty());

    let context_items: Arc<[Item]> = items
        .iter()
        .copied()
        .filter(|item| {
            !item.unavailable && (item.kind.is_playable_track() || item.video_id.is_some())
        })
        .cloned()
        .collect();

    let cards: Vec<Element<'a, UiMessage>> = items
        .into_iter()
        .map(|item| {
            let is_current = is_item_current(state, item);
            let is_playing = is_current && state.is_playing();
            let is_downloaded = is_item_downloaded(state, item);
            let on_open = open_message_for_item(item, &context_items, fallback_pl, is_current);
            let hint = on_open.hint();
            let on_play = play_action_for_item(item, &context_items, fallback_pl, is_current);

            let card = ahead(
                card(
                    item,
                    card_w,
                    is_current,
                    is_playing,
                    is_downloaded,
                    &state.images,
                    p,
                    CardActions {
                        on_open,
                        on_play,
                        on_menu: Some(UiMessage::OpenMenu(MenuAbout::Item(item.clone()))),
                    },
                ),
                hint,
            );
            draggable(card, item)
        })
        .collect();

    library_card_grid(cards, cols, COL_GAP, ROW_GAP)
}

fn library_card_grid<'a>(
    cards: Vec<Element<'a, UiMessage>>,
    columns: usize,
    col_gap: f32,
    row_gap: f32,
) -> Element<'a, UiMessage> {
    if cards.is_empty() {
        return space().height(Length::Fixed(0.0)).into();
    }

    let cols = columns.max(1);
    let mut rows: Vec<Element<'a, UiMessage>> = Vec::with_capacity(cards.len().div_ceil(cols));
    let mut iter = cards.into_iter();

    loop {
        let mut cells: Vec<Element<'a, UiMessage>> = Vec::with_capacity(cols);
        for _ in 0..cols {
            if let Some(card_el) = iter.next() {
                cells.push(
                    container(card_el)
                        .width(Length::Fill)
                        .align_x(Horizontal::Left)
                        .into(),
                );
            } else {
                break;
            }
        }

        if cells.is_empty() {
            break;
        }

        while cells.len() < cols {
            cells.push(space().width(Length::Fill).into());
        }

        rows.push(
            Row::with_children(cells)
                .spacing(col_gap)
                .width(Length::Fill)
                .into(),
        );
    }

    Column::with_children(rows)
        .spacing(row_gap)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Signed-Out Invite, Offline & Error Banners (Open Canvas — Zero Heavy Boxes)
// ---------------------------------------------------------------------------

fn signed_out_invite<'a>(p: Palette) -> Element<'a, UiMessage> {
    container(
        column![
            text("Sign in to see the playlists, songs and albums you have saved.")
                .size(15.0)
                .line_height(1.48_f32)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
            sign_in_button(p),
        ]
        .spacing(16.0)
        .max_width(520.0),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 6.0,
        right: 0.0,
        bottom: 12.0,
        left: 0.0,
    })
    .into()
}

fn sign_in_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        container(
            row![
                icons::SIGN_IN.at(15.0, p.well),
                text("Sign in")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 20.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::OpenSignInModal)
    .into()
}

fn explore_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        container(
            text("Find something new")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Explore))
    .into()
}

fn offline_full_banner<'a>(p: Palette) -> Element<'a, UiMessage> {
    let icon_badge = container(icons::CLOUD_SLASH.at(22.0, p.accent))
        .center_x(Length::Fixed(48.0))
        .center_y(Length::Fixed(48.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.08))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 24.0.into(),
            },
            ..container::Style::default()
        });

    let copy = Column::new()
        .spacing(4.0)
        .width(Length::Fill)
        .push(
            text("You're offline")
                .size(16.0)
                .font(FONT_BOLD)
                .line_height(1.2_f32)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
        )
        .push(
            text("This Library tab isn't cached offline yet. Open Downloads to listen to your saved tracks and collections.")
                .size(13.5)
                .line_height(1.4_f32)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );

    let downloads_btn = button(
        container(
            row![
                icons::DOWNLOAD_SIMPLE.at(15.0, p.well),
                text("Open Downloads")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let go_online_btn = button(
        container(
            text("Go online")
                .size(13.5)
                .font(FONT_MEDIUM)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 16.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::ToggleOfflineMode(false));

    let actions = row![go_online_btn, downloads_btn]
        .spacing(10.0)
        .align_y(Alignment::Center);

    let banner_row = row![icon_badge, copy, actions]
        .spacing(16.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    container(banner_row)
        .width(Length::Fill)
        .padding(Padding::from([16.0_f32, 18.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 14.0))
        .into()
}

fn offline_compact_banner<'a>(message: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let downloads_btn = button(
        container(
            row![
                icons::DOWNLOAD_SIMPLE.at(13.5, p.ink),
                text("Open Downloads")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(30.0))
    .padding(Padding::from([0.0_f32, 12.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let strip = row![
        icons::CLOUD_SLASH.at(15.0, p.ink2),
        text(message)
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        downloads_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    container(strip)
        .width(Length::Fill)
        .padding(Padding::from([10.0_f32, 14.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 14.0))
        .into()
}

fn inline_error_banner<'a>(error: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let retry_btn = button(
        container(
            row![
                icons::ARROW_CLOCKWISE.bold().at(13.0, p.ink),
                text("Retry")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(30.0))
    .padding(Padding::from([0.0_f32, 12.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::RefreshPage);

    let strip = row![
        icons::WARNING_CIRCLE.fill().at(15.0, p.danger),
        text(error)
            .size(13.0)
            .color(p.ink)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        retry_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    container(strip)
        .width(Length::Fill)
        .padding(Padding::from([10.0_f32, 14.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.danger.scale_alpha(if p.dark {
                0.08
            } else {
                0.06
            }))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn retry_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        container(
            row![
                icons::ARROW_CLOCKWISE.bold().at(14.0, p.well),
                text("Try again")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 20.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::RefreshPage)
    .into()
}

fn library_loading_skeleton<'a>(active_tab: LibraryTab, p: Palette) -> Element<'a, UiMessage> {
    match active_tab {
        LibraryTab::Songs => skeleton_rows(8, p),
        LibraryTab::Playlists | LibraryTab::Albums | LibraryTab::Artists | LibraryTab::Podcasts => {
            skeleton_cards(8, p)
        }
    }
}

fn tab_empty_state<'a>(active_tab: LibraryTab, p: Palette) -> Element<'a, UiMessage> {
    let (title, copy, action): (&'static str, &'static str, Element<'a, UiMessage>) =
        match active_tab {
            LibraryTab::Playlists => (
                "No playlists yet",
                "Make one with New playlist, or save one you like.",
                new_playlist_button(p),
            ),
            LibraryTab::Songs => (
                "No liked songs yet",
                "Press the heart on a song and it is kept here.",
                explore_button(p),
            ),
            LibraryTab::Albums => (
                "No albums yet",
                "Open an album and save it to keep it here.",
                explore_button(p),
            ),
            LibraryTab::Artists => (
                "No artists yet",
                "Subscribe to artists or save songs and albums by them to see them here.",
                explore_button(p),
            ),
            LibraryTab::Podcasts => (
                "No podcasts yet",
                "Save a podcast and its new episodes are easy to find.",
                explore_button(p),
            ),
        };

    container(
        column![
            text(title)
                .size(28.0)
                .font(FONT_HEADING)
                .line_height(1.15)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
            text(copy)
                .size(14.5)
                .line_height(1.48)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
            container(action).padding(Padding {
                top: 8.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        ]
        .spacing(10.0)
        .max_width(480.0),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 36.0,
        right: 0.0,
        bottom: 36.0,
        left: 0.0,
    })
    .into()
}

fn load_more_footer<'a>(loading: bool, offline: bool, p: Palette) -> Element<'a, UiMessage> {
    let label_content: Element<'a, UiMessage> = if loading {
        text("Loading more…")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None)
            .into()
    } else {
        row![
            text("Load more")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
            icons::CARET_DOWN.at(14.0, if offline { p.ink3 } else { p.ink2 }),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center)
        .into()
    };

    let btn = button(
        container(label_content)
            .height(Length::Fill)
            .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 24.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press_maybe((!loading && !offline).then_some(UiMessage::LoadMorePage));

    container(btn)
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Item Wiring, Layout & Style Helpers
// ---------------------------------------------------------------------------

fn effective_library_width(state: &UiState) -> f32 {
    const PADDING: f32 = 64.0;
    (main_pane_width(state) - PADDING).clamp(320.0, 1440.0)
}

fn item_video_id(item: &Item) -> Option<&str> {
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

fn is_item_current(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item) {
        return state.is_track_current(vid);
    }
    if let (Some(active_pl), Some(item_pl)) =
        (state.player.playlist_id.as_deref(), item_playlist_id(item))
    {
        return normalize_playlist_id(active_pl) == normalize_playlist_id(item_pl);
    }
    false
}

fn is_item_downloaded(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item) {
        return state.is_track_downloaded(vid);
    }
    if let Some(browse) = item.browse.as_ref()
        && state.downloads.collections.contains_key(&browse.id)
    {
        return true;
    }
    if let Some(pl) = item_playlist_id(item) {
        let norm = normalize_playlist_id(pl);
        if state.downloads.collections.contains_key(pl)
            || state.downloads.collections.contains_key(norm)
        {
            return true;
        }
    }
    false
}

fn play_message_for_track(
    item: &Item,
    context_items: Arc<[Item]>,
    fallback_playlist_id: Option<&str>,
) -> UiMessage {
    if item.unavailable {
        return UiMessage::Noop;
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        let playlist_id = item_playlist_id(item)
            .or(fallback_playlist_id)
            .map(str::to_owned);
        return UiMessage::PlayItem {
            item: item.clone(),
            context_items,
            playlist_id,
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

fn play_action_for_item(
    item: &Item,
    context_items: &Arc<[Item]>,
    fallback_playlist_id: Option<&str>,
    is_current: bool,
) -> Option<UiMessage> {
    if item.unavailable {
        return None;
    }
    if is_current {
        return Some(UiMessage::TogglePlayPause);
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        let play = play_message_for_track(item, Arc::clone(context_items), fallback_playlist_id);
        return Some(play.watching(false));
    }
    if let Some(ep) = item.play.as_ref() {
        return Some(UiMessage::PlayWatchEndpoint(ep.clone()));
    }
    if let Some(ep) = item.shuffle.as_ref() {
        return Some(UiMessage::PlayWatchEndpoint(ep.clone()));
    }
    if let Some(ep) = item.radio.as_ref() {
        return Some(UiMessage::StartRadio(ep.clone()));
    }
    if let Some(pid) = item_playlist_id(item) {
        return Some(UiMessage::PlayWatchEndpoint(WatchEndpoint {
            video_id: None,
            playlist_id: Some(normalize_playlist_id(pid).to_owned()),
            params: None,
            index: None,
        }));
    }
    if let Some(browse) = item.browse.as_ref()
        && browse.id.starts_with("VL")
    {
        return Some(UiMessage::PlayWatchEndpoint(WatchEndpoint {
            video_id: None,
            playlist_id: Some(normalize_playlist_id(&browse.id).to_owned()),
            params: None,
            index: None,
        }));
    }
    None
}

fn open_message_for_item(
    item: &Item,
    context_items: &Arc<[Item]>,
    fallback_playlist_id: Option<&str>,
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
        return play_message_for_track(item, Arc::clone(context_items), fallback_playlist_id)
            .watching(true);
    }
    if let Some(ep) = item.play.as_ref() {
        return UiMessage::PlayWatchEndpoint(ep.clone());
    }
    UiMessage::Noop
}

fn subtle_strip_style(p: Palette, radius: f32) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
            0.05
        } else {
            0.04
        }))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
}

fn quiet_pill_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: None,
            text_color: p.ink2,
            border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(hover_bg)),
            text_color: p.ink,
            border,
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(press_bg)),
            text_color: p.ink,
            border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: None,
            text_color: p.ink3.scale_alpha(0.45),
            border,
            ..button::Style::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;

    #[test]
    fn library_view_gates_signed_out_even_with_page_error_and_handles_all_tabs() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            state.account.signed_in = false;
            state.page_error = Some("401 Unauthorized".to_owned());

            for tab in LibraryTab::ALL {
                drop(library_view(&state, tab));
            }

            state.account.signed_in = true;
            state.config.downloads.offline_mode = true;
            drop(library_view(&state, LibraryTab::Playlists));

            state.config.downloads.offline_mode = false;
            state.page_loading = true;
            drop(library_view(&state, LibraryTab::Songs));
            drop(library_view(&state, LibraryTab::Albums));

            state.page_loading = false;
            drop(library_view(&state, LibraryTab::Artists));

            state.page_error = None;
            for tab in LibraryTab::ALL {
                drop(library_view(&state, tab));
            }
        }
    }
}

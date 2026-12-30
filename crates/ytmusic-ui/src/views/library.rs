//! Library view for `ytmusic-ui`.
//!
//! Renders an open borderless Library canvas with a 34px ExtraBold header,
//! a crisp white `"+ New playlist"` primary button when signed in, borderless
//! pill tabs across [`LibraryTab::ALL`] with a quick `"Listening history"`
//! shortcut, a strict signed-out gate with a borderless invite card, offline
//! fallbacks to Downloads, filter chips, parsed sections via
//! [`render_sections`], and `"Load more"` pagination.

use iced::alignment;
use iced::widget::{Column, Row, button, column, container, row, scrollable, space, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Theme};
use ytmusic_core::{LibraryTab, Route};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::views::home_browse::render_sections;
use crate::widgets::media::{chips_bar, empty_state, skeleton_cards, skeleton_rows};

const PAGE_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 72.0,
    left: 32.0,
};

/// Renders the Library page for `active_tab`.
///
/// - Header row shows `"Your library"` alongside a right-aligned `"+ New playlist"`
///   button emitting [`UiMessage::OpenCreatePlaylistModal`] when signed in.
/// - Toolbar renders [`LibraryTab::ALL`] borderless pills emitting
///   [`UiMessage::Navigate`] with `Route::Library { tab }`.
/// - When `!state.account.signed_in`, always renders the signed-out invitation
///   card first and never displays API errors.
/// - When signed in and offline with no cached page, renders a friendly
///   offline banner linking to Downloads.
/// - Otherwise renders optional filter chips, parsed sections via
///   [`render_sections`], and a `"Load more"` continuation button.
pub fn library_view<'a>(state: &'a UiState, active_tab: LibraryTab) -> Element<'a, UiMessage> {
    let p = state.palette;
    let offline = state.config.downloads.offline_mode;

    let mut content: Column<'a, UiMessage> = Column::new().spacing(24.0).width(Length::Fill);

    content = content.push(header_row(state.account.signed_in, p));
    content = content.push(library_tab_bar(active_tab, p));

    // Signed-out gate takes strict precedence over page errors, loading state,
    // and offline notices so signed-out users never see raw API errors.
    if !state.account.signed_in {
        content = content.push(signed_out_invite_card(p));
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
                content = content.push(library_loading_skeleton(active_tab, p));
            } else {
                content = content.push(tab_empty_state(active_tab, p));
            }
        } else {
            content = content.push(render_sections(state, &page.sections, false));
        }

        if page.continuation.is_some() {
            let loading_more = state.collection.loading_more || state.page_loading;
            content = content.push(load_more_footer(loading_more, offline, p));
        }
    } else if state.page_loading {
        content = content.push(library_loading_skeleton(active_tab, p));
    } else if let Some(err) = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|msg| !msg.is_empty())
    {
        content = content.push(empty_state(
            icons::alert(26.0, p.danger),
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

fn header_row<'a>(signed_in: bool, p: Palette) -> Element<'a, UiMessage> {
    let headline = text("Your library")
        .size(34.0)
        .font(FONT_EXTRABOLD)
        .line_height(1.04_f32)
        .color(p.ink)
        .shaping(text::Shaping::Auto);

    let mut header: Row<'a, UiMessage> = Row::new()
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(headline)
        .push(space().width(Length::Fill));

    if signed_in {
        header = header.push(new_playlist_button(p));
    }

    header.into()
}

fn new_playlist_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        row![
            icons::plus(15.0, p.well),
            text("New playlist")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([9.0_f32, 18.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::OpenCreatePlaylistModal)
    .into()
}

fn library_tab_bar<'a>(active_tab: LibraryTab, p: Palette) -> Element<'a, UiMessage> {
    let mut strip: Row<'a, UiMessage> = Row::with_capacity(LibraryTab::ALL.len() + 1)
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
        let label = text(tab.label())
            .size(13.5)
            .font(if selected { FONT_SEMIBOLD } else { FONT_MEDIUM })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None);

        let pill = button(label)
            .padding(Padding::from([8.0_f32, 16.0_f32]))
            .style(theme::pill_button_style(p, selected))
            .on_press(UiMessage::Navigate(Route::Library { tab }));

        strip = strip.push(pill);
    }

    let history_btn = button(
        text("Listening history")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([8.0_f32, 14.0_f32]))
    .style(theme::ghost_button_style(p))
    .on_press(UiMessage::Navigate(Route::History));

    strip = strip.push(history_btn);

    scrollable(strip)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(4.0)
                .scroller_width(4.0)
                .margin(0.0),
        ))
        .width(Length::Fill)
        .style(theme::subtle_scrollable_style(p))
        .into()
}

fn signed_out_invite_card<'a>(p: Palette) -> Element<'a, UiMessage> {
    let icon_badge = container(icons::library(24.0, p.accent))
        .width(Length::Fixed(52.0))
        .height(Length::Fixed(52.0))
        .center(Length::Fixed(52.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
                0.09
            } else {
                0.07
            }))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        });

    let body = column![
        icon_badge,
        column![
            text("Sign in to view your library")
                .size(22.0)
                .font(FONT_BOLD)
                .line_height(1.18_f32)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
            text("Access your saved playlists, liked songs, albums, artists, and podcasts.")
                .size(14.5)
                .line_height(1.45_f32)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(6.0)
        .width(Length::Fill),
        container(sign_in_button(p)).padding(Padding {
            top: 4.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }),
    ]
    .spacing(16.0)
    .width(Length::Fill);

    container(body)
        .width(Length::Fill)
        .max_width(560.0)
        .padding(Padding::from([26.0_f32, 28.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 16.0))
        .into()
}

fn sign_in_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        row![
            icons::log_in(15.0, p.well),
            text("Sign in")
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([10.0_f32, 22.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::OpenSignInModal)
    .into()
}

fn offline_full_banner<'a>(p: Palette) -> Element<'a, UiMessage> {
    let icon_badge = container(icons::wifi_off(22.0, p.accent))
        .center_x(Length::Fixed(48.0))
        .center_y(Length::Fixed(48.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
                0.09
            } else {
                0.07
            }))),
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
        row![
            icons::download(15.0, p.well),
            text("Open Downloads")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([9.0_f32, 18.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let go_online_btn = button(
        text("Go online")
            .size(13.5)
            .font(FONT_MEDIUM)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([9.0_f32, 15.0_f32]))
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
        .padding(Padding::from([18.0_f32, 20.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 14.0))
        .into()
}

fn offline_compact_banner<'a>(message: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let downloads_btn = button(
        row![
            icons::download(13.5, p.ink),
            text("Open Downloads")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([6.0_f32, 13.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let strip = row![
        icons::wifi_off(15.0, p.ink2),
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
        .padding(Padding::from([11.0_f32, 15.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 14.0))
        .into()
}

fn inline_error_banner<'a>(error: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let retry_btn = button(
        row![
            icons::refresh(13.0, p.ink),
            text("Retry")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(5.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([6.0_f32, 12.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::RefreshPage);

    let strip = row![
        icons::alert(15.0, p.danger),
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
        .padding(Padding::from([11.0_f32, 15.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.raise.scale_alpha(0.72))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn subtle_strip_style(p: Palette, radius: f32) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
            0.07
        } else {
            0.06
        }))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
}

fn retry_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        row![
            icons::refresh(14.0, p.well),
            text("Try again")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([9.0_f32, 20.0_f32]))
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
    match active_tab {
        LibraryTab::Playlists => empty_state(
            icons::list_music(26.0, p.ink2),
            "No playlists yet",
            "Create a new playlist or save playlists from YouTube Music to find them here.",
            Some(new_playlist_button(p)),
            p,
        ),
        LibraryTab::Songs => empty_state(
            icons::music(26.0, p.ink2),
            "No saved songs yet",
            "Songs you like or add to your library will appear here.",
            None,
            p,
        ),
        LibraryTab::Albums => empty_state(
            icons::disc(26.0, p.ink2),
            "No saved albums yet",
            "Albums you add to your library will appear here.",
            None,
            p,
        ),
        LibraryTab::Artists => empty_state(
            icons::user(26.0, p.ink2),
            "No artists yet",
            "Artists you subscribe to or save songs from will appear here.",
            None,
            p,
        ),
        LibraryTab::Podcasts => empty_state(
            icons::radio(26.0, p.ink2),
            "No saved podcasts yet",
            "Podcasts and shows you add to your library will appear here.",
            None,
            p,
        ),
    }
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
            icons::chevron_down(14.0, if offline { p.ink3 } else { p.ink2 }),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center)
        .into()
    };

    let btn = button(label_content)
        .padding(Padding::from([10.0_f32, 24.0_f32]))
        .style(theme::secondary_button_style(p))
        .on_press_maybe((!loading && !offline).then_some(UiMessage::LoadMorePage));

    container(btn)
        .width(Length::Fill)
        .align_x(alignment::Horizontal::Center)
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        })
        .into()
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

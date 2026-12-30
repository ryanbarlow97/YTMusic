//! Search view for `ytmusic-ui`.
//!
//! Renders an open borderless search canvas with a 34px ExtraBold header,
//! recent search history pills, graceful offline banners, borderless filter
//! chips, all parsed catalog sections via [`render_sections`], and `"Load more"`
//! pagination.

use iced::alignment;
use iced::widget::{Column, Row, button, container, row, scrollable, space, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Theme};
use ytmusic_core::Route;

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

const MAX_HISTORY_CHIP_CHARS: usize = 42;

/// Renders the Search page for the active `query`.
///
/// - When `query.trim().is_empty()`, shows clickable recent search history
///   chips (with per-item removal and a `"Clear"` control) followed by the
///   Search empty state.
/// - When offline with no cached page, shows an offline banner linking straight
///   to Downloads.
/// - When a search [`ytmusic_core::Page`] is loaded, renders filter chips via
///   [`chips_bar`], all parsed sections via [`render_sections`], and a
///   `"Load more"` continuation control when available.
pub fn search_view<'a>(state: &'a UiState, query: &'a str) -> Element<'a, UiMessage> {
    let p = state.palette;
    let trimmed = query.trim();
    let offline = state.config.downloads.offline_mode;

    let mut content: Column<'a, UiMessage> = Column::new().spacing(24.0).width(Length::Fill);

    content = content.push(header_row(
        trimmed,
        state.page_loading && !trimmed.is_empty() && state.current_page.is_some(),
        p,
    ));

    if trimmed.is_empty() {
        if offline {
            content = content.push(offline_compact_banner(
                "Offline mode is active — search needs an internet connection.",
                p,
            ));
        }

        let history_terms: Vec<&'a str> = state
            .search
            .history
            .iter()
            .map(String::as_str)
            .filter(|entry| !entry.trim().is_empty())
            .collect();

        if !history_terms.is_empty() {
            content = content.push(recent_history_section(&history_terms, p));
        }

        content = content.push(empty_state(
            icons::search(26.0, p.ink2),
            "Search YouTube Music",
            "Find songs, albums, artists, playlists, and podcasts.",
            None,
            p,
        ));
    } else if offline && state.current_page.is_none() {
        content = content.push(offline_full_banner(p));
    } else if let Some(page) = state.current_page.as_ref() {
        if offline {
            content = content.push(offline_compact_banner(
                "Offline mode — showing cached search results.",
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
                content = content.push(search_loading_skeleton(p));
            } else {
                content = content.push(empty_state(
                    icons::search(26.0, p.ink2),
                    "No results found",
                    "Try different keywords, check your spelling, or switch filter tabs.",
                    None,
                    p,
                ));
            }
        } else {
            content = content.push(render_sections(state, &page.sections, false));
        }

        if page.continuation.is_some() {
            let loading_more = state.collection.loading_more || state.page_loading;
            content = content.push(load_more_footer(loading_more, offline, p));
        }
    } else if state.page_loading {
        content = content.push(search_loading_skeleton(p));
    } else if let Some(err) = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|msg| !msg.is_empty())
    {
        content = content.push(empty_state(
            icons::alert(26.0, p.danger),
            "Couldn't load search results",
            err,
            Some(retry_button(p)),
            p,
        ));
    } else {
        content = content.push(empty_state(
            icons::search(26.0, p.ink2),
            "No results yet",
            "Refresh to search YouTube Music for this query.",
            Some(retry_button(p)),
            p,
        ));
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

fn header_row<'a>(trimmed_query: &'a str, updating: bool, p: Palette) -> Element<'a, UiMessage> {
    let headline: Element<'a, UiMessage> = if trimmed_query.is_empty() {
        text("Search")
            .size(34.0)
            .font(FONT_EXTRABOLD)
            .line_height(1.04_f32)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .into()
    } else {
        text(format!("Results for \"{trimmed_query}\""))
            .size(34.0)
            .font(FONT_EXTRABOLD)
            .line_height(1.08_f32)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .into()
    };

    let mut row_el: Row<'a, UiMessage> = Row::new()
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(container(headline).width(Length::Fill));

    if updating {
        row_el = row_el.push(
            text("Updating…")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(p.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    row_el.into()
}

fn recent_history_section<'a>(history: &[&'a str], p: Palette) -> Element<'a, UiMessage> {
    let title_row = row![
        icons::clock(14.0, p.ink3),
        text("Recent searches")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
        space().width(Length::Fill),
        button(
            row![
                icons::trash(13.0, p.ink3),
                text("Clear")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([5.0_f32, 10.0_f32]))
        .style(theme::ghost_button_style(p))
        .on_press(UiMessage::SearchClearHistory),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut chips_row: Row<'a, UiMessage> = Row::with_capacity(history.len())
        .spacing(8.0)
        .width(Length::Fill);

    for &term in history {
        chips_row = chips_row.push(history_chip(term, p));
    }

    let wrapped_chips: Element<'a, UiMessage> = chips_row.wrap().vertical_spacing(8.0).into();

    Column::new()
        .spacing(12.0)
        .width(Length::Fill)
        .push(title_row)
        .push(wrapped_chips)
        .into()
}

fn history_chip<'a>(term: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let display_label = truncate_chip_label(term, MAX_HISTORY_CHIP_CHARS);

    let pick_btn = button(
        row![
            icons::clock(12.5, p.ink3),
            text(display_label)
                .size(13.5)
                .font(FONT_MEDIUM)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 7.0,
        right: 6.0,
        bottom: 7.0,
        left: 13.0,
    })
    .style(history_pick_button_style(p))
    .on_press(UiMessage::SearchPickSuggestion(term.to_owned()));

    let remove_btn = button(icons::close(12.0, p.ink3))
        .padding(Padding::from([6.0_f32, 8.0_f32]))
        .style(history_remove_button_style(p))
        .on_press(UiMessage::SearchRemoveHistory(term.to_owned()));

    let chip_bg = p.ink.scale_alpha(if p.dark { 0.09 } else { 0.07 });

    container(
        row![pick_btn, remove_btn]
            .spacing(2.0)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 4.0,
        bottom: 0.0,
        left: 0.0,
    })
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(chip_bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn history_pick_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(if p.dark { 0.12 } else { 0.09 });
    let press_bg = p.ink.scale_alpha(if p.dark { 0.18 } else { 0.14 });

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink,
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
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn history_remove_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if p.dark { 0.12 } else { 0.09 };
    let press_alpha = if p.dark { 0.18 } else { 0.14 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(hover_alpha))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(press_alpha))),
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
            text("Search requires an internet connection. Open Downloads to play your saved music offline.")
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

fn search_loading_skeleton<'a>(p: Palette) -> Element<'a, UiMessage> {
    Column::new()
        .spacing(24.0)
        .width(Length::Fill)
        .push(skeleton_rows(4, p))
        .push(skeleton_cards(4, p))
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

fn truncate_chip_label(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;

    #[test]
    fn truncate_chip_label_respects_unicode_char_bounds() {
        assert_eq!(truncate_chip_label("  daft punk  ", 42), "daft punk");
        assert_eq!(truncate_chip_label("東京事変", 4), "東京事変");
        assert_eq!(truncate_chip_label("東京事変バンド", 5), "東京事変…");
    }

    #[test]
    fn search_view_builds_empty_history_and_offline_states() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            state.search.history = vec!["Daft Punk".to_owned(), "Boards of Canada".to_owned()];

            drop(search_view(&state, ""));
            drop(search_view(&state, "   "));

            state.config.downloads.offline_mode = true;
            drop(search_view(&state, ""));
            drop(search_view(&state, "Daft Punk"));

            state.config.downloads.offline_mode = false;
            state.page_loading = true;
            drop(search_view(&state, "Daft Punk"));

            state.page_loading = false;
            state.page_error = Some("Network unreachable".to_owned());
            drop(search_view(&state, "Daft Punk"));
        }
    }
}

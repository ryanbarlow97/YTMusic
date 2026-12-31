//! A page that did not load, as in Electron's `Problem.vue`.

use iced::widget::{button, column, container, text};
use iced::{Element, Length, Padding};

use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_SEMIBOLD};
use crate::views::home_browse::page_pad_x;

pub fn problem<'a>(state: &'a UiState, reason: &'a str) -> Element<'a, UiMessage> {
    let p = state.palette;
    let reason = if state.is_cut_off || reason.starts_with("network error") {
        "There is no connection to YouTube Music. The page loads as soon as there is one."
    } else {
        reason
    };
    let title = text("This page did not load")
        .size(26.0)
        .font(FONT_BOLD)
        .color(p.ink);
    let reason = text(reason)
        .size(15.0)
        .line_height(1.45)
        .color(p.ink2)
        .wrapping(text::Wrapping::WordOrGlyph);
    let again = button(text("Try again").size(14.0).font(FONT_SEMIBOLD))
        .padding([9.0, 18.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::RefreshPage);
    let words = column![
        title,
        reason,
        container(again).padding(Padding::ZERO.top(6.0))
    ]
    .spacing(12.0)
    .max_width(460.0);
    container(words)
        .width(Length::Fill)
        .padding([state.viewport_h * 0.12, page_pad_x(state)])
        .into()
}

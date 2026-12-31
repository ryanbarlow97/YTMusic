//! A page that did not load, as in Electron's `Problem.vue`.

use iced::widget::{button, column, container, row, text};
use iced::{Element, Length, Padding};
use ytmusic_core::Route;

use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_SEMIBOLD};
use crate::views::home_browse::page_pad_x;

pub fn problem(state: &UiState) -> Element<'_, UiMessage> {
    let p = state.palette;
    let is_offline = state.config.downloads.offline_mode;
    let reason = state.page_error.as_deref().unwrap_or_default();
    let (title, reason) = if is_offline {
        (
            "You’re in offline mode",
            "Online pages aren’t available while offline mode is on. You can listen to your downloaded \
             music instead.",
        )
    } else if state.is_cut_off || reason.starts_with("network error") {
        (
            "This page did not load",
            "There is no connection to YouTube Music. The page loads as soon as there is one.",
        )
    } else {
        ("This page did not load", reason)
    };
    let title = text(title).size(26.0).font(FONT_BOLD).color(p.ink);
    let reason = text(reason)
        .line_height(1.4)
        .color(p.ink2)
        .wrapping(text::Wrapping::WordOrGlyph);
    let pill = |label| button(text(label).font(FONT_SEMIBOLD)).padding([9.0, 18.0]);
    let again = pill("Try again").on_press(UiMessage::RefreshPage);
    let actions = if is_offline {
        let downloads = Route::Downloads {
            collection_id: None,
        };
        let downloads = pill("Go to downloads")
            .style(theme::primary_button_style(p))
            .on_press(UiMessage::Navigate(downloads));
        row![downloads, again.style(theme::secondary_button_style(p))]
    } else {
        row![again.style(theme::primary_button_style(p))]
    };
    let actions = container(actions.spacing(8.0)).padding(Padding::ZERO.top(6.0));
    let words = column![title, reason, actions]
        .spacing(12.0)
        .max_width(460.0);
    container(words)
        .width(Length::Fill)
        .padding([state.viewport_h * 0.12, page_pad_x(state)])
        .into()
}

//! The list of devices that the music can play on, above the dock.

use iced::widget::{button, column, container, opaque, row, scrollable, space, text};
use iced::{Alignment, Element, Length, Padding, border};

use crate::icons::{self, Icon};
use crate::state::{UiMessage, UiState};
use crate::theme::{FONT_HEADING, FONT_SEMIBOLD, Palette};
use crate::widgets::click_away::click_away;
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::icon_button;
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::scroll_bar;
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::tip::tip;

const DOCK: f32 = 80.0;
const WIDTH: f32 = 320.0;
const ROW: f32 = 52.0;
/// There is room for so many from the start, so that nothing moves when one is found.
const ROWS: f32 = 4.0;

pub fn devices_overlay(state: &UiState) -> Option<Element<'_, UiMessage>> {
    let cast = &state.cast;
    if !cast.open {
        return None;
    }
    let p = state.shell_palette;
    let close = icons::X.at(16.0, p.ink2).into();
    let close = icon_button(close, 36.0, false, p, Some(UiMessage::ToggleDevices));
    let title = text("Play on").size(21.0).font(FONT_HEADING).color(p.ink);
    let title = row![title, space::horizontal(), tip(close, "Close", p)];
    let looks = if cast.is_cut_off {
        "Devices can’t be looked for."
    } else {
        "Looking for devices on your network…"
    };
    let looks = text(looks).size(13.0).color(p.ink2);
    let head = column![title.align_y(Alignment::Center), looks];
    let head = container(head).padding(Padding {
        top: 14.0,
        right: 12.0,
        bottom: 10.0,
        left: 20.0,
    });

    let is_here = cast.on.is_none() && cast.starting.is_none();
    let here = device(p, icons::MONITOR, "This computer", None, is_here, None);
    let others = cast.devices.iter().map(|one| {
        let is_it = |other: &ytmusic_core::CastDevice| other.id == one.id;
        let is_starting = cast.starting.as_ref().is_some_and(is_it);
        let about = match is_starting {
            true if cast.has_to_allow => Some("Allow it on its screen"),
            true => Some("Starting…"),
            false => None,
        };
        let is_on = is_starting || (cast.starting.is_none() && cast.on.as_ref().is_some_and(is_it));
        device(
            p,
            icons::SCREENCAST,
            &one.name,
            about,
            is_on,
            Some(one.id.clone()),
        )
    });
    let list = column![here].extend(others).padding([0.0, 8.0]);
    let list = smooth(
        scrollable(list)
            .width(Length::Fill)
            .height(ROW * ROWS)
            .direction(scroll_bar::over())
            .style(scroll_bar::style(p)),
    );

    let card = container(column![head, list])
        .width(WIDTH)
        .padding(Padding::ZERO.bottom(8.0))
        .max_height((state.viewport_h - DOCK - 104.0).max(200.0))
        .clip(true);
    let glass = Frost::new(p, 22.0).tint(p.raise, 0.9).blur(28.0, 1.6);
    let card = click_away(opaque(frosted(glass, card)), UiMessage::LeavePopovers);
    let place = container(card)
        .align_right(Length::Fill)
        .align_bottom(Length::Fill)
        .padding(Padding::ZERO.right(20.0).bottom(DOCK + 32.0));
    Some(place.into())
}

fn device<'a>(
    p: Palette,
    icon: Icon,
    name: &'a str,
    about: Option<&'a str>,
    is_on: bool,
    id: Option<String>,
) -> Element<'a, UiMessage> {
    let ink = if is_on { p.accent } else { p.ink };
    let name = clip_text(name).size(15.0).font(FONT_SEMIBOLD).color(ink);
    let about = about.map(|about| text(about).size(13.0).color(p.ink2));
    let words = column![name].push(about).width(Length::Fill);
    let check = is_on.then(|| icons::CHECK.bold().at(16.0, p.accent));
    let content = row![icon.at(20.0, ink), words]
        .push(check)
        .spacing(12.0)
        .align_y(Alignment::Center);
    button(container(content).center_y(Length::Fill))
        .width(Length::Fill)
        .height(ROW)
        .padding([0.0, 12.0])
        .style(move |_, status| {
            let is_over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: is_over.then(|| p.ink.scale_alpha(0.08).into()),
                border: border::rounded(12.0),
                ..button::Style::default()
            }
        })
        .on_press(UiMessage::PlayOn(id))
        .into()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ytmusic_core::CastDevice;

    pub(crate) fn tv() -> CastDevice {
        CastDevice {
            id: "tv".to_owned(),
            name: "Living room TV".to_owned(),
            address: [192, 168, 1, 2].into(),
            port: 8009,
        }
    }

    #[test]
    fn it_builds_with_a_device_that_asks_first() {
        let mut state = UiState::default();
        state.cast.open = true;
        state.cast.devices = vec![tv()];
        state.cast.starting = Some(tv());
        state.cast.has_to_allow = true;
        assert!(devices_overlay(&state).is_some());
    }
}

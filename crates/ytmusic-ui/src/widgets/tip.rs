//! What a button does, once the pointer rests on it for a while.

use iced::time::Duration;
use iced::widget::{container, text, tooltip};
use iced::{Background, Border, Color, Element, Shadow, Theme, Vector};
use std::borrow::Cow;

use crate::theme::{FONT_MEDIUM, Palette};

const REST: Duration = Duration::from_millis(500);

/// Below the pointer's target, like everywhere but in the player.
pub fn tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    label: impl Into<Cow<'a, str>>,
    palette: Palette,
) -> Element<'a, M> {
    tip_at(content, label, tooltip::Position::Bottom, palette)
}

pub fn tip_at<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    label: impl Into<Cow<'a, str>>,
    position: tooltip::Position,
    palette: Palette,
) -> Element<'a, M> {
    let label = label.into();
    if label.is_empty() {
        return content.into();
    }
    let words = text(label)
        .size(12.0)
        .font(FONT_MEDIUM)
        .color(palette.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);
    tooltip(content, container(words).padding([5.0, 10.0]), position)
        .gap(8.0)
        .padding(0.0)
        .delay(REST)
        .style(move |_: &Theme| tooltip_box_style(palette))
        .into()
}

fn tooltip_box_style(palette: Palette) -> container::Style {
    container::Style {
        text_color: Some(palette.ink),
        background: Some(Background::Color(if palette.dark {
            palette.raise2
        } else {
            palette.surface
        })),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.40 } else { 0.14 }),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..container::Style::default()
    }
}

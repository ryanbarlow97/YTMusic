//! A coloured tile that opens a mood or a genre, as in Electron's `Sections.vue`.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::alignment::Vertical;
use iced::widget::image::Handle;
use iced::widget::{container, image, space, stack, text};
use iced::{Background, Color, ContentFit, Element, Length, Padding};
use ytmusic_core::Item;

use crate::theme::{FONT_LABEL, Palette};
use crate::widgets::hover_row::{Frame, hover_row};

const HEIGHT: f32 = 92.0;
const RADIUS: f32 = 14.0;
/// The background is even enough to be drawn this small and scaled up.
const DRAWN: (u32, u32) = (64, 32);
/// About as wide as a tile gets.
const WIDTH: f32 = 224.0;

pub fn mood_tile<'a, Message: Clone + 'a>(
    item: &'a Item,
    palette: Palette,
    on_open: Message,
) -> Element<'a, Message> {
    let colour = item.colour.map_or(palette.glow[0], |rgb| {
        let [_, r, g, b] = rgb.to_be_bytes();
        Color::from_rgb8(r, g, b)
    });
    let frame = Frame {
        height: HEIGHT,
        radius: RADIUS,
        surface: Box::new(|_, _| None),
        on_play: Some(Box::new(move || on_open.clone())),
        on_menu: None,
    };
    hover_row(frame, move |hovered| {
        let ground = image(ground(colour, hovered))
            .width(Length::Fill)
            .height(Length::Fixed(HEIGHT))
            .content_fit(ContentFit::Fill)
            .border_radius(RADIUS);
        let edge = container(
            container(space())
                .width(Length::Fill)
                .height(1.0)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::WHITE.scale_alpha(0.14))),
                    ..container::Style::default()
                }),
        )
        .padding([0.0, RADIUS / 2.0]);
        let title = container(
            text(item.title.as_str())
                .size(17.0)
                .font(FONT_LABEL)
                .line_height(1.12)
                .color(Color::WHITE)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Bottom)
        .padding(Padding::from([14.0, 16.0]))
        .clip(true);
        stack![ground, edge, title].into()
    })
}

/// The background in this colour, which is only made once.
fn ground(colour: Color, hovered: bool) -> Handle {
    thread_local! {
        static MADE: RefCell<HashMap<([u8; 4], bool), Handle>> = RefCell::default();
    }
    MADE.with_borrow_mut(|made| {
        // Only the colour of a sleeve can be any other than the few that moods have
        if made.len() > 200 {
            made.clear();
        }
        made.entry((colour.into_rgba8(), hovered))
            .or_insert_with(|| {
                let (width, height) = DRAWN;
                Handle::from_rgba(width, height, paint(colour, hovered))
            })
            .clone()
    })
}

/// From 82% of the colour down to 42% along 150 degrees, and darker behind the title.
fn paint(colour: Color, hovered: bool) -> Vec<u8> {
    let (width, height) = DRAWN;
    let (sin, cos) = 150.0_f32.to_radians().sin_cos();
    let length = WIDTH * sin.abs() + HEIGHT * cos.abs();
    let [r, g, b, _] = colour.into_linear();
    let light = if hovered { 1.18 } else { 1.0 };
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let down = (y as f32 + 0.5) / height as f32;
        let shade = 1.0 - 0.34 * ((down - 0.36) / 0.64).clamp(0.0, 1.0);
        for x in 0..width {
            let across = (x as f32 + 0.5) / width as f32;
            let along = ((across - 0.5) * WIDTH * sin - (down - 0.5) * HEIGHT * cos) / length + 0.5;
            // So much of a colour in OKLAB is its cube in linear light
            let part = (0.82 - 0.40 * along).powi(3);
            let shown = Color::from_linear_rgba(r * part, g * part, b * part, 1.0);
            pixels.extend(
                [shown.r, shown.g, shown.b]
                    .map(|part| ((part * shade * light).clamp(0.0, 1.0) * 255.0).round() as u8),
            );
            pixels.push(255);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_runs_from_bright_to_dark_in_its_own_colour() {
        let blue = Color::from_rgb8(0x7c, 0x92, 0xb8);
        let pixels = paint(blue, false);
        let at = |x: u32, y: u32| {
            let from = ((y * DRAWN.0 + x) * 4) as usize;
            [pixels[from], pixels[from + 1], pixels[from + 2]]
        };
        // color-mix(in oklch, #7c92b8 82%, black) is #5e6f8d
        let [r, g, b] = at(0, 0);
        assert!(r.abs_diff(0x5e) < 4 && g.abs_diff(0x6f) < 4 && b.abs_diff(0x8d) < 4);
        let [r, g, b] = at(DRAWN.0 - 1, DRAWN.1 - 1);
        assert!(b > g && g > r && b < 60);

        let hovered = paint(blue, true);
        assert!(hovered[0] > pixels[0]);
    }
}

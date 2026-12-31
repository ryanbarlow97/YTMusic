//! The scroll bar of everything except the page, which has [`page_scroll`](super::page_scroll).
//!
//! As in Electron's `tokens.css` it has 12 px to itself and the thumb stays 3 px away from every side of
//! them, so it never touches a row. Iced has no such gap above and below, but a clear border does the same.

use iced::widget::{container, scrollable};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use crate::theme::Palette;

/// What a list leaves free next to its rows.
pub const ROOM: f32 = 12.0;
const GAP: f32 = 3.0;

fn bar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new()
        .width(ROOM)
        .scroller_width(ROOM)
        .margin(0.0)
}

/// For lists that always leave [`ROOM`] for it, so that nothing moves once there is more to scroll
/// (`scrollbar-gutter: stable`).
pub fn over() -> scrollable::Direction {
    scrollable::Direction::Vertical(bar())
}

/// Takes its room from the content while there is something to scroll.
pub fn beside() -> scrollable::Direction {
    scrollable::Direction::Vertical(bar().spacing(0.0))
}

/// Not to be seen until the pointer is over what scrolls.
pub fn style(p: Palette) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let rail = move |alpha: f32| scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(if alpha > 0.0 {
                p.ink.scale_alpha(alpha)
            } else {
                Color::TRANSPARENT
            }),
            border: Border {
                color: Color::TRANSPARENT,
                width: GAP,
                radius: (ROOM / 2.0).into(),
            },
        },
    };

    move |_theme, status| {
        let (vertical, horizontal) = match status {
            scrollable::Status::Active { .. } => (0.0, 0.0),
            scrollable::Status::Hovered {
                is_vertical_scrollbar_hovered: vertical,
                is_horizontal_scrollbar_hovered: horizontal,
                ..
            }
            | scrollable::Status::Dragged {
                is_vertical_scrollbar_dragged: vertical,
                is_horizontal_scrollbar_dragged: horizontal,
                ..
            } => {
                let alpha = |on_it: bool| if on_it { 0.38 } else { 0.20 };
                (alpha(vertical), alpha(horizontal))
            }
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail(vertical),
            horizontal_rail: rail(horizontal),
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(p.glass),
                border: Border {
                    color: p.border_strong,
                    width: 1.0,
                    radius: 999.0.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.45 } else { 0.16 }),
                    offset: Vector::ZERO,
                    blur_radius: 12.0,
                },
                icon: p.ink2,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;

    #[test]
    fn the_thumb_shows_under_the_pointer_and_keeps_its_distance() {
        for dark in [true, false] {
            let p = Palette::build(Seed::DEFAULT, dark);
            let look = |status| style(p)(&p.iced_theme(), status).vertical_rail.scroller;
            let hovered = |on_it| scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: false,
                is_vertical_scrollbar_hovered: on_it,
                is_horizontal_scrollbar_disabled: true,
                is_vertical_scrollbar_disabled: false,
            };
            let rest = look(scrollable::Status::Active {
                is_horizontal_scrollbar_disabled: true,
                is_vertical_scrollbar_disabled: false,
            });
            assert_eq!(rest.background, Background::Color(Color::TRANSPARENT));
            let near = look(hovered(false));
            assert_eq!(near.background, Background::Color(p.ink.scale_alpha(0.20)));
            assert_eq!(near.border.color, Color::TRANSPARENT);
            assert_eq!(near.border.width, 3.0);
            let on_it = look(hovered(true));
            assert_eq!(on_it.background, Background::Color(p.ink.scale_alpha(0.38)));
        }
    }
}

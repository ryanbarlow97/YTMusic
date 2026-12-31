//! A row of cards under its heading, as in Electron's `Shelf.vue`.
//!
//! The arrows are only there when the row does not fit, and one of them is dimmed at either end.

use std::hash::{DefaultHasher, Hash, Hasher};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::alignment::Vertical;
use iced::time::Instant;
use iced::widget::{Row, Space, container, scrollable};
use iced::{
    Color, Element, Event, Length, Padding, Point, Rectangle, Renderer, Size, Theme, Vector, mouse,
    window,
};

use super::lyrics_follow::Glide;
use super::smooth_scroll::smooth;
use super::tip::tip;
use crate::icons;
use crate::theme::Palette;

const ARROW: f32 = 36.0;
const ARROW_GAP: f32 = 6.0;
const HEADING_GAP: f32 = 8.0;
const BELOW_HEADING: f32 = 12.0;
/// Less than this out of sight is not worth an arrow.
const SLACK: f32 = 8.0;
/// How much of the row an arrow moves on by.
const STEP: f32 = 0.85;

/// Room around the cards inside the row, so that their shadows are not cut off, and how far the row
/// reaches out of its space.
#[derive(Debug, Clone, Copy)]
pub struct Rail {
    side: f32,
    above: f32,
    below: f32,
    bleed: f32,
}

impl Rail {
    pub const PLAIN: Self = Self {
        side: 4.0,
        above: 4.0,
        below: 30.0,
        bleed: 0.0,
    };
    /// Cards have 12 px of padding of their own.
    pub const CARDS: Self = Self {
        bleed: 12.0,
        ..Self::PLAIN
    };
    /// In the side panel.
    pub const NARROW: Self = Self {
        bleed: 6.0,
        ..Self::PLAIN
    };
    pub const FEATURES: Self = Self {
        side: 16.0,
        above: 12.0,
        below: 40.0,
        bleed: 0.0,
    };

    const fn out(self) -> f32 {
        self.side + self.bleed
    }

    /// The width that the cards share when `space` is there for the shelf.
    pub const fn room(self, space: f32) -> f32 {
        space + 2.0 * self.bleed
    }
}

/// `of` tells one row from another, so that a new one starts at its beginning.
pub fn shelf<'a, Message: 'a>(
    of: impl Hash,
    heading: Option<Element<'a, Message>>,
    cards: Vec<Element<'a, Message>>,
    gap: f32,
    rail: Rail,
    palette: Palette,
) -> Element<'a, Message> {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    let strip = Row::with_children(cards)
        .spacing(gap)
        .align_y(Vertical::Top)
        .padding(Padding {
            top: rail.above,
            right: rail.side,
            bottom: rail.below,
            left: rail.side,
        });
    let row = smooth(
        scrollable(strip)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::hidden(),
            ))
            .width(Length::Fill)
            .style(super::cards::shelf_scrollable_style),
    );
    Element::new(Shelf {
        of: hasher.finish(),
        has_heading: heading.is_some(),
        parts: [
            heading.unwrap_or_else(|| Space::new().into()),
            row,
            arrow(icons::CARET_LEFT, "Scroll back", palette),
            arrow(icons::CARET_RIGHT, "Scroll on", palette),
        ],
        rail,
        ink: palette.ink,
        rest: palette.ink2,
    })
}

fn arrow<'a, Message: 'a>(
    icon: icons::Icon,
    name: &'static str,
    palette: Palette,
) -> Element<'a, Message> {
    let sign = container(icon.bold().size(18.0)).center(ARROW);
    tip(sign, name, palette)
}

struct Shelf<'a, Message> {
    of: u64,
    has_heading: bool,
    /// The heading, the row and the signs on the arrows.
    parts: [Element<'a, Message>; 4],
    rail: Rail,
    ink: Color,
    rest: Color,
}

#[derive(Debug, Default)]
struct State {
    of: u64,
    place: Place,
    glide: Option<(Glide, f32)>,
    /// The arrow under the pointer.
    over: Option<usize>,
}

/// How far the row can scroll, and how far it has.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Place {
    reach: f32,
    offset: f32,
}

impl Place {
    /// Whether the arrow back and the one on do anything.
    fn can(self, arrow: usize) -> bool {
        if arrow == 0 {
            self.offset >= SLACK
        } else {
            self.offset <= self.reach - SLACK
        }
    }
}

/// Reads where the row is, after moving it if asked to.
struct Reading {
    to: Option<f32>,
    place: Place,
}

impl Operation for Reading {
    fn traverse(&mut self, _operate: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        let reach = (content.width - bounds.width).max(0.0);
        let mut offset = translation.x;
        if let Some(to) = self.to {
            offset = to.clamp(0.0, reach);
            state.scroll_to(AbsoluteOffset {
                x: Some(offset),
                y: None,
            });
        }
        self.place = Place { reach, offset };
    }
}

/// Where an arrow leads: the card that is nearest to most of a row further on comes first.
fn landing(place: Place, width: f32, on: bool, cards: impl Iterator<Item = f32>) -> f32 {
    let step = if on { STEP } else { -STEP };
    let to = place.offset + (width * step).round();
    let far = |card: &f32| (card - to).abs();
    cards
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap_or(to)
        .clamp(0.0, place.reach)
}

impl<Message> Shelf<'_, Message> {
    fn read(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        to: Option<f32>,
    ) -> Place {
        let mut reading = Reading {
            to,
            place: Place::default(),
        };
        self.parts[1].as_widget_mut().operate(
            &mut tree.children[1],
            layout.child(1),
            renderer,
            &mut reading,
        );
        reading.place
    }

    /// Where the parts are that can be seen.
    fn shown(layout: Layout<'_>) -> impl Iterator<Item = (usize, Layout<'_>)> {
        let places = layout.children().enumerate();
        places.filter_map(|(part, place)| match part {
            0 | 1 => Some((part, place)),
            _ => (place.bounds().width > 0.0).then(|| (part, place.child(0))),
        })
    }

    /// The arrow under the pointer that does something.
    fn arrow_at(place: Place, layout: Layout<'_>, cursor: mouse::Cursor) -> Option<usize> {
        (0..2).find(|&arrow| {
            place.reach > SLACK
                && place.can(arrow)
                && cursor.is_over(layout.child(2 + arrow).bounds())
        })
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Shelf<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            of: self.of,
            ..State::default()
        })
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let width = limits.max().width;
        let out = self.rail.out();
        let mut lay = |part: usize, width: f32| {
            let limits = layout::Limits::new(Size::ZERO, Size::new(width, f32::INFINITY));
            self.parts[part]
                .as_widget_mut()
                .layout(&mut tree.children[part], renderer, &limits)
        };

        let row = lay(1, width + 2.0 * out);
        let inside = row
            .children()
            .first()
            .map_or(0.0, |strip| strip.size().width);
        let overflows = inside > row.size().width + SLACK;
        let arrows = 2.0 * ARROW + ARROW_GAP;
        let heading = lay(
            0,
            if overflows {
                width - arrows - HEADING_GAP
            } else {
                width
            },
        );
        let mut top = 0.0;
        let mut below = 0.0;
        if self.has_heading || overflows {
            top = heading.size().height.max(ARROW);
            below = BELOW_HEADING;
        }
        let heading_y = top - heading.size().height;

        let mut arrow = |part: usize, x: f32| {
            let sign = lay(part, ARROW);
            let size = if overflows {
                Size::new(ARROW, ARROW)
            } else {
                Size::ZERO
            };
            layout::Node::with_children(size, vec![sign]).move_to(Point::new(x, top - ARROW))
        };
        let back = arrow(2, width - arrows);
        let on = arrow(3, width - ARROW);

        let row_y = top + below - self.rail.above;
        let height = row_y + row.size().height - self.rail.below;
        layout::Node::with_children(
            Size::new(width, height),
            vec![
                heading.move_to(Point::new(0.0, heading_y)),
                row.move_to(Point::new(-out, row_y)),
                back,
                on,
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for part in 0..2 {
                self.parts[part].as_widget_mut().operate(
                    &mut tree.children[part],
                    layout.child(part),
                    renderer,
                    operation,
                );
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let another = tree.state.downcast_ref::<State>().of != self.of;
        let mut place = self.read(tree, layout, renderer, another.then_some(0.0));
        let state = tree.state.downcast_mut::<State>();
        if another {
            *state = State {
                of: self.of,
                ..State::default()
            };
        }

        let row = layout.child(1);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(arrow) = Self::arrow_at(place, layout, cursor) {
                    // A second press goes on from where the first one leads
                    let from = state.glide.map_or(place.offset, |(_, to)| to);
                    let strip = row.child(0);
                    let start = strip.bounds().x + self.rail.side;
                    let to = landing(
                        Place {
                            offset: from,
                            ..place
                        },
                        row.bounds().width,
                        arrow == 1,
                        strip.children().map(|card| card.bounds().x - start),
                    );
                    match &mut state.glide {
                        Some((_, goal)) => *goal = to,
                        None => {
                            state.glide = Some((Glide::new(place.offset, Instant::now()), to));
                        }
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { .. }) if cursor.is_over(row.bounds()) => {
                state.glide = None;
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some((glide, to)) = &mut state.glide {
                    let to = *to;
                    let mut next = glide.step(to, *now);
                    if glide.is_there(to) {
                        next = to;
                        state.glide = None;
                    } else {
                        shell.request_redraw();
                    }
                    place = self.read(tree, layout, renderer, Some(next));
                }
            }
            _ => {}
        }

        for (part, layout) in Self::shown(layout) {
            self.parts[part].as_widget_mut().update(
                &mut tree.children[part],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        if !matches!(event, Event::Window(_)) {
            place = self.read(tree, layout, renderer, None);
        }
        let over = Self::arrow_at(place, layout, cursor);
        let state = tree.state.downcast_mut::<State>();
        if state.place != place || state.over != over {
            state.place = place;
            state.over = over;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<State>().over.is_some() {
            return mouse::Interaction::Pointer;
        }
        (0..2)
            .map(|part| {
                self.parts[part].as_widget().mouse_interaction(
                    &tree.children[part],
                    layout.child(part),
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for part in 0..2 {
            self.parts[part].as_widget().draw(
                &tree.children[part],
                renderer,
                theme,
                style,
                layout.child(part),
                cursor,
                viewport,
            );
        }

        let state = tree.state.downcast_ref::<State>();
        for arrow in 0..2 {
            let bounds = layout.child(2 + arrow).bounds();
            if bounds.width <= 0.0 {
                continue;
            }
            let (fill, sign) = if state.over == Some(arrow) {
                (0.15, self.ink)
            } else {
                (0.09, self.rest)
            };
            let shown = if state.place.can(arrow) { 1.0 } else { 0.32 };
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: iced::border::rounded(ARROW / 2.0),
                    ..Quad::default()
                },
                self.ink.scale_alpha(fill * shown),
            );
            self.parts[2 + arrow].as_widget().draw(
                &tree.children[2 + arrow],
                renderer,
                theme,
                &renderer::Style {
                    text_color: sign.scale_alpha(shown),
                },
                layout.child(2 + arrow).child(0),
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let parts = self.parts.iter_mut().zip(&mut tree.children);
        parts
            .zip(Self::shown(layout))
            .find_map(|((part, tree), (_, layout))| {
                part.as_widget_mut()
                    .overlay(tree, layout, renderer, viewport, translation)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards() -> impl Iterator<Item = f32> {
        (0..20_u8).map(|card| f32::from(card) * 180.0)
    }

    #[test]
    fn arrows_land_on_a_card() {
        let start = Place {
            reach: 2700.0,
            offset: 0.0,
        };
        assert_eq!(landing(start, 908.0, true, cards()), 720.0);
        let middle = Place {
            offset: 720.0,
            ..start
        };
        assert_eq!(landing(middle, 908.0, true, cards()), 1440.0);
        assert_eq!(landing(middle, 908.0, false, cards()), 0.0);
        let near_the_end = Place {
            offset: 2520.0,
            ..start
        };
        assert_eq!(landing(near_the_end, 908.0, true, cards()), 2700.0);
    }

    #[test]
    fn arrows_rest_at_the_ends() {
        let place = |offset| Place {
            reach: 500.0,
            offset,
        };
        assert!(!place(0.0).can(0) && place(0.0).can(1));
        assert!(place(200.0).can(0) && place(200.0).can(1));
        assert!(place(500.0).can(0) && !place(500.0).can(1));
    }
}

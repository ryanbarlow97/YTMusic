//! Has the menu of a button open below it and not at the pointer.

use std::cell::Cell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::widget::stack;
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

const GAP: f32 = 4.0;

/// Notes in `spot` where the menu goes when `button` is let go.
pub fn menu_spot<'a, Message: 'a>(
    button: impl Into<Element<'a, Message>>,
    spot: &'a Cell<Option<Point>>,
) -> Element<'a, Message> {
    stack![button.into(), Element::new(MenuSpot { spot })].into()
}

/// Lies over the button without getting in its way.
struct MenuSpot<'a> {
    spot: &'a Cell<Option<Point>>,
}

impl<Message> Widget<Message, Theme, Renderer> for MenuSpot<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let button = layout.bounds();
        if matches!(event, Event::Mouse(mouse::Event::ButtonReleased(_))) && cursor.is_over(button)
        {
            let below = Point::new(button.x, button.y + button.height + GAP);
            self.spot.set(Some(below));
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }
}

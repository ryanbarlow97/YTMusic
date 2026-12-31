//! Notices the pointer only when it really moves.
//!
//! The `on_enter` and `on_move` of iced's mouse area also fire when something appears or scrolls beneath a
//! pointer that stays where it is.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::widget::stack;
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse};

/// Publishes `message` for every move of the pointer over `content`.
pub fn pointer_moves<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    message: Message,
) -> Element<'a, Message> {
    stack![content.into(), Element::new(PointerMoves { message })].into()
}

/// Lies over the content without getting in its way.
struct PointerMoves<Message> {
    message: Message,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for PointerMoves<Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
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
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }))
            && cursor.is_over(layout.bounds())
        {
            shell.publish(self.message.clone());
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

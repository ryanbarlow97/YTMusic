//! Tells the app what is about to be opened, so that it is there by the time of the click.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::time::{Duration, Instant};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, window};

/// As long as in Electron's `hint`.
const REST: Duration = Duration::from_millis(80);

/// Publishes `hint` once the pointer rests on `content` or presses it.
pub fn ahead<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    hint: Option<Message>,
) -> Element<'a, Message> {
    Element::new(Ahead {
        content: content.into(),
        hint,
    })
}

/// A message that may open something.
pub trait Hints: Sized {
    /// What to send ahead of it.
    fn hint(&self) -> Option<Self>;
}

struct Ahead<'a, Message> {
    content: Element<'a, Message>,
    hint: Option<Message>,
}

/// Whether the pointer has been somewhere for long enough.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Rest {
    #[default]
    Away,
    /// Since when it has been there.
    Over(Instant),
    Told,
}

impl Rest {
    /// Whether to send the hint now, which is once each time that the pointer is `over` it.
    pub fn is_due<M>(&mut self, over: bool, event: &Event, shell: &mut Shell<'_, M>) -> bool {
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        );
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => Some(*now),
            _ => None,
        };
        *self = match *self {
            _ if !over => Self::Away,
            Self::Told => Self::Told,
            Self::Over(since)
                if pressed || now.is_some_and(|now| now.duration_since(since) >= REST) =>
            {
                *self = Self::Told;
                return true;
            }
            Self::Over(since) => {
                if now.is_some() {
                    shell.request_redraw_at(since + REST);
                }
                Self::Over(since)
            }
            Self::Away => {
                shell.request_redraw();
                Self::Over(Instant::now())
            }
        };
        false
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Ahead<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Rest>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Rest::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        if let Some(hint) = &self.hint {
            let over = layout
                .bounds()
                .intersection(viewport)
                .is_some_and(|seen| cursor.is_over(seen));
            let rest = tree.state.downcast_mut::<Rest>();
            if rest.is_due(over, event, shell) {
                shell.publish(hint.clone());
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

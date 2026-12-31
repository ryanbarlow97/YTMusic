//! A row that shows more of itself while the pointer is on it, plays on a click and has a menu.
//!
//! Only what it shows at the moment is built, as a list has many of them.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, touch, window,
};

/// What the row looks like and does, apart from its content.
pub struct Frame<'a, Message> {
    pub height: f32,
    pub radius: f32,
    /// The colour behind it, by whether it is hovered and pressed.
    pub surface: Box<dyn Fn(bool, bool) -> Option<Color> + 'a>,
    /// Nothing for a row that cannot be played.
    pub on_play: Option<Box<dyn Fn() -> Message + 'a>>,
    pub on_menu: Option<Box<dyn Fn() -> Message + 'a>>,
}

/// `content` makes what is in the row, by whether it is hovered.
pub fn hover_row<'a, Message: 'a>(
    frame: Frame<'a, Message>,
    content: impl Fn(bool) -> Element<'a, Message> + 'a,
) -> Element<'a, Message> {
    Element::new(HoverRow {
        frame,
        make: Box::new(content),
        content: None,
    })
}

struct HoverRow<'a, Message> {
    frame: Frame<'a, Message>,
    make: Box<dyn Fn(bool) -> Element<'a, Message> + 'a>,
    /// With whether it is the hovered one.
    content: Option<(bool, Element<'a, Message>)>,
}

#[derive(Debug, Default)]
struct State {
    hovered: bool,
    pressed: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for HoverRow<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    // Which content it is depends on the state, so this has to wait for the layout
    fn diff(&self, _tree: &mut Tree) {}

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.frame.height))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let hovered = tree.state.downcast_ref::<State>().hovered;
        if self.content.as_ref().is_none_or(|(of, _)| *of != hovered) {
            self.content = Some((hovered, (self.make)(hovered)));
        }
        let size = Size::new(limits.max().width, self.frame.height);
        let Some((_, content)) = &mut self.content else {
            return layout::Node::new(size);
        };
        tree.diff_children(std::slice::from_ref(content));
        let inner = content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        layout::Node::with_children(size, vec![inner])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        if let Some((_, content)) = &mut self.content {
            operation.traverse(&mut |operation| {
                content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout.child(0),
                    renderer,
                    operation,
                );
            });
        }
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
        let hovered = cursor.is_over(layout.bounds());
        let state = tree.state.downcast_mut::<State>();
        if state.hovered != hovered {
            state.hovered = hovered;
            shell.invalidate_layout();
            shell.request_redraw();
        }

        let for_all = matches!(
            event,
            Event::Window(window::Event::RedrawRequested(_))
                | Event::Mouse(
                    mouse::Event::CursorMoved { .. }
                        | mouse::Event::CursorLeft
                        | mouse::Event::ButtonReleased(_)
                )
                | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. })
        );
        if (hovered || for_all)
            && let Some((_, content)) = &mut self.content
        {
            content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.child(0),
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        let state = tree.state.downcast_mut::<State>();
        if shell.is_event_captured() {
            if std::mem::take(&mut state.pressed) {
                shell.request_redraw();
            }
            return;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if hovered && self.frame.on_play.is_some() =>
            {
                state.pressed = true;
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
                if std::mem::take(&mut state.pressed) =>
            {
                if hovered && let Some(play) = &self.frame.on_play {
                    shell.publish(play());
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Touch(touch::Event::FingerLost { .. }) if std::mem::take(&mut state.pressed) => {
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) if hovered => {
                if let Some(menu) = &self.frame.on_menu {
                    shell.publish(menu());
                    shell.capture_event();
                }
            }
            _ => {}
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
        let inside = self
            .content
            .as_ref()
            .map_or(mouse::Interaction::None, |(_, content)| {
                content.as_widget().mouse_interaction(
                    &tree.children[0],
                    layout.child(0),
                    cursor,
                    viewport,
                    renderer,
                )
            });
        if inside == mouse::Interaction::None
            && self.frame.on_play.is_some()
            && cursor.is_over(layout.bounds())
        {
            return mouse::Interaction::Pointer;
        }
        inside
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
        let State { hovered, pressed } = tree.state.downcast_ref::<State>();
        if let Some(colour) = (self.frame.surface)(*hovered, *pressed) {
            renderer.fill_quad(
                Quad {
                    bounds: layout.bounds(),
                    border: iced::border::rounded(self.frame.radius),
                    ..Quad::default()
                },
                colour,
            );
        }
        if let Some((_, content)) = &self.content {
            content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.child(0),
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
        let (_, content) = self.content.as_mut()?;
        content.as_widget_mut().overlay(
            tree.children.first_mut()?,
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }
}

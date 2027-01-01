//! Lets the sidebar and the side panel be dragged wider, as in Electron. The keyboard gets to the edge of the
//! sidebar with Tab, after all lists, and moves it with the arrow keys.
//!
//! Wraps the row of panes. The place to grab lies mostly in the gap next to a pane, so that the sidebar's
//! scroll bar can still be reached.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, window,
};

use super::key_list;

/// How far the place to grab reaches into the gap, the sidebar and the side panel.
const INTO_GAP: f32 = 8.0;
const INTO_SIDEBAR: f32 = 3.0;
const INTO_PANEL: f32 = 6.0;
/// The line that shows what will move.
const LINE: f32 = 2.0;
const LINE_INSET: f32 = 16.0;
/// How far an arrow key goes.
const STEP: f32 = 16.0;

/// The panes that can be dragged, with how wide they are now.
#[derive(Clone)]
pub struct Edges<Message> {
    pub sidebar: Option<f32>,
    pub panel: Option<f32>,
    /// With the width that the pointer asks for, which may be too much or too little.
    pub on_sidebar: fn(f32) -> Message,
    pub on_panel: fn(f32) -> Message,
    pub on_done: Message,
    /// With how much wider it should be.
    pub on_key: fn(f32) -> Message,
    /// Whether nothing is in front that takes the keys.
    pub is_open: bool,
    pub line: Color,
}

pub fn pane_edges<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    edges: Edges<Message>,
) -> Element<'a, Message> {
    Element::new(PaneEdges {
        content: content.into(),
        edges,
    })
}

struct PaneEdges<'a, Message> {
    content: Element<'a, Message>,
    edges: Edges<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Sidebar,
    Panel,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    edge: Edge,
    /// Where the pointer was, and how wide the pane.
    from: f32,
    width: f32,
}

impl Held {
    fn width_at(&self, x: f32) -> f32 {
        match self.edge {
            Edge::Sidebar => self.width + x - self.from,
            Edge::Panel => self.width + self.from - x,
        }
    }
}

#[derive(Debug)]
struct State {
    /// Of the sidebar's edge.
    keys: key_list::State,
    held: Option<Held>,
    over: Option<Edge>,
    /// A width was sent since the last frame, and this is the next one.
    sent: bool,
    next: Option<f32>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            keys: key_list::State::of_edge(),
            held: None,
            over: None,
            sent: false,
            next: None,
        }
    }
}

impl<Message: Clone> Edges<Message> {
    fn width(&self, edge: Edge) -> Option<f32> {
        match edge {
            Edge::Sidebar => self.sidebar,
            Edge::Panel => self.panel,
        }
    }

    /// Where a pane can be grabbed, within the row of all panes.
    fn target(&self, edge: Edge, row: Rectangle) -> Option<Rectangle> {
        let width = self.width(edge)?;
        let (x, across) = match edge {
            Edge::Sidebar => (row.x + width - INTO_SIDEBAR, INTO_SIDEBAR + INTO_GAP),
            Edge::Panel => (row.x + row.width - width - INTO_GAP, INTO_GAP + INTO_PANEL),
        };
        Some(Rectangle {
            x,
            width: across,
            ..row
        })
    }

    fn line(&self, edge: Edge, row: Rectangle) -> Option<Rectangle> {
        let width = self.width(edge)?;
        Some(Rectangle {
            x: match edge {
                Edge::Sidebar => row.x + width - LINE,
                Edge::Panel => row.x + row.width - width,
            },
            y: row.y + LINE_INSET,
            width: LINE,
            height: (row.height - 2.0 * LINE_INSET).max(0.0),
        })
    }

    fn at(&self, cursor: mouse::Cursor, row: Rectangle) -> Option<Edge> {
        [Edge::Sidebar, Edge::Panel].into_iter().find(|edge| {
            self.target(*edge, row)
                .is_some_and(|target| cursor.is_over(target))
        })
    }

    fn message(&self, edge: Edge, width: f32) -> Message {
        match edge {
            Edge::Sidebar => (self.on_sidebar)(width),
            Edge::Panel => (self.on_panel)(width),
        }
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for PaneEdges<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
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
        if self.edges.sidebar.is_some() {
            let keys = &mut tree.state.downcast_mut::<State>().keys;
            operation.focusable(None, layout.bounds(), keys);
            operation.custom(None, layout.bounds(), keys);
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
        let state = tree.state.downcast_mut::<State>();
        let row = layout.bounds();
        let over = self.edges.at(cursor, row);
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(arrow @ (Named::ArrowLeft | Named::ArrowRight)),
                modifiers: Modifiers::NONE,
                ..
            }) if state.keys.has_keys && self.edges.is_open && self.edges.sidebar.is_some() => {
                let by = if *arrow == Named::ArrowLeft {
                    -STEP
                } else {
                    STEP
                };
                shell.publish((self.edges.on_key)(by));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if state.keys.has_keys {
                    state.keys.unfocus();
                    shell.request_redraw();
                }
                if let Some(edge) = over
                    && let Some(width) = self.edges.width(edge)
                    && let Some(at) = cursor.position()
                {
                    state.held = Some(Held {
                        edge,
                        from: at.x,
                        width,
                    });
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(held) = state.held
                    && let Some(at) = cursor.land().position()
                {
                    // Every width lays out the whole window, so there is one for each frame at most
                    let width = held.width_at(at.x);
                    if state.sent {
                        state.next = Some(width);
                    } else {
                        state.sent = true;
                        shell.publish(self.edges.message(held.edge, width));
                    }
                    shell.request_redraw();
                    shell.capture_event();
                }
            }
            Event::Window(window::Event::RedrawRequested(_)) => {
                state.sent = false;
                if let Some(held) = state.held
                    && let Some(width) = state.next.take()
                {
                    state.sent = true;
                    shell.publish(self.edges.message(held.edge, width));
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(window::Event::Unfocused) => {
                if let Some(held) = state.held.take() {
                    if let Some(width) = state.next.take() {
                        shell.publish(self.edges.message(held.edge, width));
                    }
                    shell.publish(self.edges.on_done.clone());
                    shell.request_redraw();
                }
            }
            _ => {}
        }
        let over = state.held.map(|held| held.edge).or(over);
        if over != state.over {
            state.over = over;
            shell.request_redraw();
        }

        if !shell.is_event_captured() {
            let wheel = matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. }));
            let cursor = if over.is_some() && !wheel {
                cursor.levitate()
            } else {
                cursor
            };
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
            return mouse::Interaction::ResizingColumn;
        }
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
        let state = tree.state.downcast_ref::<State>();
        let over = state.over;
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            if over.is_some() {
                cursor.levitate()
            } else {
                cursor
            },
            viewport,
        );
        let keys = state.keys.shows_ring && self.edges.is_open;
        let shown = over.or(keys.then_some(Edge::Sidebar));
        if let Some(line) = shown.and_then(|edge| self.edges.line(edge, layout.bounds())) {
            renderer.with_layer(layout.bounds(), |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds: line,
                        border: iced::border::rounded(LINE / 2.0),
                        ..Quad::default()
                    },
                    self.edges.line,
                );
            });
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    const ROW: Rectangle = Rectangle {
        x: 10.0,
        y: 60.0,
        width: 1700.0,
        height: 850.0,
    };

    fn edges(sidebar: Option<f32>, panel: Option<f32>) -> Edges<f32> {
        Edges {
            sidebar,
            panel,
            on_sidebar: |width| width,
            on_panel: |width| width,
            on_done: 0.0,
            on_key: |by| by,
            is_open: true,
            line: Color::WHITE,
        }
    }

    #[test]
    fn panes_are_grabbed_at_their_edges() {
        let both = edges(Some(280.0), Some(348.0));
        let at = |edges: &Edges<f32>, x: f32| {
            edges.at(mouse::Cursor::Available(Point::new(x, 400.0)), ROW)
        };
        // The sidebar ends at 290 and its scroll bar 3 px before that; the panel starts at 1362
        assert_eq!(at(&both, 286.0), None);
        assert_eq!(at(&both, 289.0), Some(Edge::Sidebar));
        assert_eq!(at(&both, 296.0), Some(Edge::Sidebar));
        assert_eq!(at(&both, 299.0), None);
        assert_eq!(at(&both, 1353.0), None);
        assert_eq!(at(&both, 1356.0), Some(Edge::Panel));
        assert_eq!(at(&both, 1366.0), Some(Edge::Panel));
        assert_eq!(at(&both, 1369.0), None);
        assert_eq!(at(&edges(Some(280.0), None), 1360.0), None);
        assert_eq!(at(&edges(None, None), 290.0), None);
    }

    #[test]
    fn each_pane_grows_away_from_its_side_of_the_window() {
        let held = |edge| Held {
            edge,
            from: 500.0,
            width: 300.0,
        };
        assert_eq!(held(Edge::Sidebar).width_at(540.0), 340.0);
        assert_eq!(held(Edge::Panel).width_at(540.0), 260.0);
    }
}

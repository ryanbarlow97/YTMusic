//! Dragging songs onto playlists and into the queue, as in Electron.
//!
//! A [`drag_source`] says that a song has been picked up. From then on the [`drag_layer`] around the window
//! leads the way: it shows what is dragged at the pointer, asks every [`drop_target`] whether the pointer is
//! on it, and says where the song was let go of.

use std::borrow::Cow;
use std::cell::RefCell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, border, mouse,
};
use ytmusic_core::Item;

/// How far the pointer moves while pressed before it is not a click any more.
const SLACK: f32 = 4.0;
/// Where the ghost is from the pointer.
const GHOST: Vector = Vector::new(12.0, -14.0);
const LINE: f32 = 2.0;
const LINE_INSET: f32 = 8.0;

/// The songs that are being dragged.
#[derive(Debug, Clone)]
pub struct Drag {
    pub items: Vec<Item>,
    /// Its place in the queue, if it was taken from there.
    pub from: Option<usize>,
    /// What it would land on.
    pub over: Option<DropTarget>,
    found: Found,
}

/// Where the first target that has the pointer on it says so.
#[derive(Debug, Clone, Default)]
struct Found(RefCell<Option<DropTarget>>);

impl Found {
    fn report(&self, target: &DropTarget) {
        self.0.borrow_mut().get_or_insert_with(|| target.clone());
    }

    fn take(&self) -> Option<DropTarget> {
        let found = self.0.borrow_mut().take();
        found.filter(|target| *target != DropTarget::Cover)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    NewPlaylist,
    Playlist {
        id: String,
        title: String,
    },
    /// In the queue, before the song that is at this place now.
    Queue(usize),
    QueueEnd,
    /// Something that lies over the others and takes nothing.
    Cover,
}

impl Drag {
    pub fn new(items: Vec<Item>, from: Option<usize>) -> Self {
        Self {
            items,
            from,
            over: None,
            found: Found::default(),
        }
    }

    /// What to call them.
    pub fn title(&self) -> Cow<'_, str> {
        match self.items.as_slice() {
            [item] => Cow::Borrowed(&item.title),
            items => Cow::Owned(format!("{} tracks", items.len())),
        }
    }

    pub fn is_over(&self, target: &DropTarget) -> bool {
        self.over.as_ref() == Some(target)
    }
}

/// A message that can say that a song has been picked up.
pub trait Drags {
    fn picked_up(item: &Item) -> Self;
}

/// The song in `item`, if it is one that can be dragged.
pub fn song_id(item: &Item) -> Option<&str> {
    let of_play = || item.play.as_ref()?.video_id.as_deref();
    item.video_id
        .as_deref()
        .or_else(|| item.kind.is_playable_track().then(of_play).flatten())
        .filter(|id| !id.is_empty() && !item.unavailable)
}

/// Lets `content` be dragged if `item` is a song.
pub fn draggable<'a, Message: Drags + 'a>(
    content: impl Into<Element<'a, Message>>,
    item: &'a Item,
) -> Element<'a, Message> {
    drag_source(
        content,
        song_id(item).map(|_| move || Message::picked_up(item)),
    )
}

/// Publishes what `picked_up` makes once the pointer has pressed `content` and moves away.
pub fn drag_source<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    picked_up: Option<impl Fn() -> Message + 'a>,
) -> Element<'a, Message> {
    Element::new(DragSource {
        content: content.into(),
        picked_up: picked_up.map(|picked_up| Box::new(picked_up) as Box<dyn Fn() -> Message + 'a>),
    })
}

struct DragSource<'a, Message> {
    content: Element<'a, Message>,
    picked_up: Option<Box<dyn Fn() -> Message + 'a>>,
}

/// Where the pointer pressed it.
#[derive(Default)]
struct Pressed(Option<Point>);

impl<Message> Widget<Message, Theme, Renderer> for DragSource<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Pressed>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Pressed::default())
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
        let content = &mut tree.children[0];
        if let (Some(picked_up), Event::Mouse(event)) = (&self.picked_up, event) {
            let Pressed(pressed) = tree.state.downcast_mut();
            match event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    *pressed = layout
                        .bounds()
                        .intersection(viewport)
                        .and_then(|seen| cursor.position_over(seen));
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) => *pressed = None,
                mouse::Event::CursorMoved { .. }
                    if let (Some(from), Some(at)) = (*pressed, cursor.land().position())
                        && from.distance(at) > SLACK =>
                {
                    *pressed = None;
                    // Lets go of what was pressed without that being a click
                    self.content.as_widget_mut().update(
                        content,
                        &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                        layout,
                        mouse::Cursor::Unavailable,
                        renderer,
                        clipboard,
                        shell,
                        viewport,
                    );
                    shell.publish(picked_up());
                    shell.capture_event();
                    return;
                }
                _ => {}
            }
        }
        self.content.as_widget_mut().update(
            content, event, layout, cursor, renderer, clipboard, shell, viewport,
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

/// Shows where a song would land.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// A line along the top, or the bottom.
    Before(Color),
    After(Color),
    /// A frame around it with these corners.
    Around(Color, f32),
}

/// Takes what is dragged over it. Without a `drag` or a `target` it is only its content.
pub fn drop_target<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    drag: Option<&'a Drag>,
    target: impl Into<Option<DropTarget>>,
) -> DropPlace<'a, Message> {
    DropPlace {
        content: content.into(),
        target: drag
            .zip(target.into())
            .map(|(drag, target)| (drag, target.clone(), target)),
        mark: None,
    }
}

pub struct DropPlace<'a, Message> {
    content: Element<'a, Message>,
    /// For the upper half and the lower one.
    target: Option<(&'a Drag, DropTarget, DropTarget)>,
    mark: Option<Mark>,
}

impl<Message> DropPlace<'_, Message> {
    /// Another target for the lower half.
    #[must_use]
    pub fn below(mut self, below: Option<DropTarget>) -> Self {
        if let (Some((_, _, lower)), Some(below)) = (&mut self.target, below) {
            *lower = below;
        }
        self
    }

    #[must_use]
    pub fn mark(mut self, mark: Option<Mark>) -> Self {
        self.mark = mark;
        self
    }
}

impl<'a, Message: 'a> From<DropPlace<'a, Message>> for Element<'a, Message> {
    fn from(place: DropPlace<'a, Message>) -> Self {
        Self::new(place)
    }
}

impl<Message> Widget<Message, Theme, Renderer> for DropPlace<'_, Message> {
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
        let bounds = layout.bounds();
        if let Some((drag, upper, lower)) = &self.target
            && let Some(seen) = bounds.intersection(viewport)
            && let Some(at) = cursor.land().position_over(seen)
        {
            drag.found.report(if at.y > bounds.center_y() {
                lower
            } else {
                upper
            });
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
        let bounds = layout.bounds();
        let line = |y: f32| Rectangle {
            x: bounds.x + LINE_INSET,
            y: y - LINE / 2.0,
            width: bounds.width - 2.0 * LINE_INSET,
            height: LINE,
        };
        let (quad, fill) = match self.mark {
            None => return,
            Some(Mark::Before(color)) => (line(bounds.y), color),
            Some(Mark::After(color)) => (line(bounds.y + bounds.height), color),
            Some(Mark::Around(color, radius)) => {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: border::rounded(radius).color(color).width(LINE),
                        ..Quad::default()
                    },
                    Color::TRANSPARENT,
                );
                return;
            }
        };
        renderer.fill_quad(
            Quad {
                bounds: quad,
                ..Quad::default()
            },
            fill,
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

/// How far the ghost is from the corner of `window`, which it does not leave.
fn ghost_place(at: Point, size: Size, window: Rectangle) -> Vector {
    let place = at - window.position() + GHOST;
    let room = window.size() - size;
    Vector::new(
        place.x.min(room.width - LINE_INSET).max(0.0).round(),
        place.y.min(room.height).max(0.0).round(),
    )
}

/// Lies around everything that takes part. `ghost` is what is shown at the pointer.
pub fn drag_layer<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    drag: Option<(&'a Drag, Element<'a, Message>)>,
    on_over: fn(Option<DropTarget>) -> Message,
    on_drop: fn(Option<DropTarget>) -> Message,
) -> Element<'a, Message> {
    let mut children = vec![content.into()];
    let drag = drag.map(|(drag, ghost)| {
        children.push(ghost);
        drag
    });
    Element::new(DragLayer {
        children,
        drag,
        on_over,
        on_drop,
    })
}

struct DragLayer<'a, Message> {
    /// The content, and the ghost during a drag.
    children: Vec<Element<'a, Message>>,
    drag: Option<&'a Drag>,
    on_over: fn(Option<DropTarget>) -> Message,
    on_drop: fn(Option<DropTarget>) -> Message,
}

#[derive(Default)]
struct Held {
    is_down: bool,
    over: Option<DropTarget>,
}

impl<Message> Widget<Message, Theme, Renderer> for DragLayer<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Held>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Held::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        self.children[0].as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let nodes: Vec<_> = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .enumerate()
            .map(|(place, (child, tree))| {
                let limits = if place == 0 { *limits } else { limits.loose() };
                child.as_widget_mut().layout(tree, renderer, &limits)
            })
            .collect();
        layout::Node::with_children(nodes[0].size(), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.children[0].as_widget_mut().operate(
            &mut tree.children[0],
            layout.child(0),
            renderer,
            operation,
        );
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
        let held = tree.state.downcast_mut::<Held>();
        let was_down = held.is_down;
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => held.is_down = true,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => held.is_down = false,
            _ => {}
        }
        let Some(drag) = self.drag else {
            held.over = None;
            self.children[0].as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.child(0),
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            return;
        };

        if let Event::Mouse(mouse::Event::ButtonPressed(_)) = event {
            shell.capture_event();
            // It was let go of where nobody saw it
            if !was_down
                || matches!(
                    event,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                )
            {
                shell.publish((self.on_drop)(None));
            }
            return;
        }
        if !was_down {
            shell.publish((self.on_drop)(None));
            return;
        }

        // Nothing is hovered meanwhile, but the wheel still turns what is below
        let is_wheel = matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. }));
        let below = if is_wheel { cursor } else { cursor.levitate() };
        drag.found.take();
        self.children[0].as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.child(0),
            below,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let found = drag.found.take();

        let held = tree.state.downcast_mut::<Held>();
        if held.is_down {
            if held.over != found {
                held.over.clone_from(&found);
                shell.publish((self.on_over)(found));
            }
        } else {
            shell.publish((self.on_drop)(found));
            shell.capture_event();
        }
        if matches!(event, Event::Mouse(_)) {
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
        if let Some(drag) = self.drag {
            return match (&drag.over, drag.from) {
                (Some(DropTarget::Queue(_) | DropTarget::QueueEnd), Some(_)) | (None, _) => {
                    mouse::Interaction::Grabbing
                }
                _ => mouse::Interaction::Copy,
            };
        }
        self.children[0].as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(0),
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
        let below = if self.drag.is_some() {
            cursor.levitate()
        } else {
            cursor
        };
        self.children[0].as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.child(0),
            below,
            viewport,
        );
        let (Some(ghost), Some(at)) = (self.children.get(1), cursor.position()) else {
            return;
        };
        let bounds = layout.bounds();
        let away = ghost_place(at, layout.child(1).bounds().size(), bounds);
        renderer.with_layer(bounds, |renderer| {
            renderer.with_translation(away, |renderer| {
                ghost.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    style,
                    layout.child(1),
                    mouse::Cursor::Unavailable,
                    &(bounds - away),
                );
            });
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if self.drag.is_some() {
            return None;
        }
        self.children[0].as_widget_mut().overlay(
            &mut tree.children[0],
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ghost_stays_in_the_window() {
        let window = Rectangle::with_size(Size::new(1000.0, 600.0));
        let at = |x, y| ghost_place(Point::new(x, y), Size::new(200.0, 34.0), window);
        assert_eq!(at(300.4, 200.0), Vector::new(312.0, 186.0));
        assert_eq!(at(950.0, 2.0), Vector::new(792.0, 0.0));
        assert_eq!(at(2.0, 599.0), Vector::new(14.0, 566.0));
    }

    #[test]
    fn the_first_target_under_the_pointer_wins() {
        let found = Found::default();
        found.report(&DropTarget::Queue(3));
        found.report(&DropTarget::QueueEnd);
        assert_eq!(found.take(), Some(DropTarget::Queue(3)));
        assert_eq!(found.take(), None);
        // What lies over the others hides them
        found.report(&DropTarget::Cover);
        found.report(&DropTarget::QueueEnd);
        assert_eq!(found.take(), None);
    }
}

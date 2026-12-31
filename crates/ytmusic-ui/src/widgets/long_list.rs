//! A list of rows of one height, of which only those on the screen and around it are built.
//!
//! The window is built anew many times a second while music plays, and a playlist can have thousands of
//! rows.

use std::ops::Range;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse, window,
};

use crate::image_cache::ImageCache;

/// Rows built above and below the screen, and how near to the last of them it gets before there are more.
const AROUND: usize = 14;
const NEAR: usize = 4;
/// Until it is known where the screen is.
const AT_FIRST: usize = 30;

/// `row` makes the row at a place. It has to be `height` high.
pub fn long_list<'a, Message: 'a>(
    count: usize,
    height: f32,
    spacing: f32,
    images: &'a ImageCache,
    row: impl Fn(usize) -> Element<'a, Message> + 'a,
) -> Element<'a, Message> {
    Element::new(LongList {
        count,
        height,
        step: height + spacing,
        images,
        row: Box::new(row),
        rows: Vec::new(),
        built: 0..0,
    })
}

struct LongList<'a, Message> {
    count: usize,
    height: f32,
    step: f32,
    images: &'a ImageCache,
    row: Box<dyn Fn(usize) -> Element<'a, Message> + 'a>,
    rows: Vec<Element<'a, Message>>,
    built: Range<usize>,
}

struct State {
    /// The rows to build.
    wanted: Range<usize>,
    /// The ones that the children of the tree belong to.
    known: Range<usize>,
}

/// The rows of `count` that `top` to `bottom` touches.
fn touched(top: f32, bottom: f32, step: f32, count: usize) -> Range<usize> {
    let end = ((bottom / step).ceil().max(0.0) as usize).min(count);
    let start = ((top / step).floor().max(0.0) as usize).min(end);
    start..end
}

/// What to build instead of `built`, if the rows on the screen are too near to its ends.
fn other_rows(built: &Range<usize>, seen: &Range<usize>, count: usize) -> Option<Range<usize>> {
    let start = seen.start.saturating_sub(NEAR);
    let end = (seen.end + NEAR).min(count);
    if seen.is_empty() || (built.start <= start && built.end >= end) {
        return None;
    }
    Some(seen.start.saturating_sub(AROUND)..(seen.end + AROUND).min(count))
}

impl<Message> LongList<'_, Message> {
    /// Builds what is missing, and hands every row the state it had.
    fn build(&mut self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        let end = state.wanted.end.min(self.count);
        let wanted = state.wanted.start.min(end)..end;
        if self.built != wanted {
            let before = self.built.clone();
            let mut rows: Vec<_> = self.rows.drain(..).map(Some).collect();
            self.rows = wanted
                .clone()
                .map(|place| {
                    before
                        .contains(&place)
                        .then(|| rows[place - before.start].take())
                        .flatten()
                        .unwrap_or_else(|| (self.row)(place))
                })
                .collect();
            self.built = wanted.clone();
            if !before.is_empty() {
                self.images.more_of_the_page();
            }
        }

        let mut trees: Vec<_> = tree.children.drain(..).map(Some).collect();
        let known = std::mem::replace(&mut state.known, wanted.clone());
        tree.children = wanted
            .zip(&self.rows)
            .map(|(place, row)| {
                let tree = known
                    .contains(&place)
                    .then(|| trees.get_mut(place - known.start).and_then(Option::take))
                    .flatten();
                match tree {
                    Some(mut tree) => {
                        tree.diff(row.as_widget());
                        tree
                    }
                    None => Tree::new(row),
                }
            })
            .collect();
    }

    fn all_height(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            self.count as f32 * self.step - (self.step - self.height)
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for LongList<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            wanted: 0..AT_FIRST,
            known: 0..0,
        })
    }

    // Which rows there are is only known when they are laid out
    fn diff(&self, _tree: &mut Tree) {}

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.build(tree);
        let width = limits.max().width;
        let limits = layout::Limits::new(Size::ZERO, Size::new(width, self.height));
        let rows = self
            .built
            .clone()
            .zip(&mut self.rows)
            .zip(&mut tree.children)
            .map(|((place, row), tree)| {
                row.as_widget_mut()
                    .layout(tree, renderer, &limits)
                    .move_to(Point::new(0.0, place as f32 * self.step))
            })
            .collect();
        layout::Node::with_children(Size::new(width, self.all_height()), rows)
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
            for ((row, tree), layout) in self
                .rows
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                row.as_widget_mut()
                    .operate(tree, layout, renderer, operation);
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
        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            let top = viewport.y - layout.bounds().y;
            let seen = touched(top, top + viewport.height, self.step, self.count);
            if let Some(wanted) = other_rows(&self.built, &seen, self.count) {
                tree.state.downcast_mut::<State>().wanted = wanted;
                // Comes back with the new rows before anything is drawn
                shell.invalidate_layout();
                return;
            }
        }
        for ((row, tree), layout) in self
            .rows
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            row.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        self.rows
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .filter(|(_, layout)| cursor.is_over(layout.bounds()))
            .map(|((row, tree), layout)| {
                row.as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        for ((row, tree), layout) in self
            .rows
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .filter(|(_, layout)| layout.bounds().intersects(viewport))
        {
            row.as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
        overlay::from_children(
            &mut self.rows,
            tree,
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

    #[test]
    fn finds_the_rows_on_the_screen() {
        assert_eq!(touched(0.0, 560.0, 56.0, 1000), 0..10);
        assert_eq!(touched(30.0, 590.0, 56.0, 1000), 0..11);
        assert_eq!(touched(-400.0, 160.0, 56.0, 1000), 0..3);
        assert_eq!(touched(55_900.0, 56_460.0, 56.0, 1000), 998..1000);
        // Below or above the list
        assert!(touched(-900.0, -340.0, 56.0, 1000).is_empty());
        assert!(touched(60_000.0, 60_560.0, 56.0, 1000).is_empty());
    }

    #[test]
    fn there_are_always_rows_where_the_screen_is() {
        let count = 700;
        let mut built = 0..AT_FIRST;
        let mut changes = 0;
        let mut look = |top: f32| {
            let seen = touched(top, top + 900.0, 56.0, count);
            if let Some(other) = other_rows(&built, &seen, count) {
                built = other;
                changes += 1;
            }
            assert!(built.start <= seen.start && built.end >= seen.end);
            assert!(built.len() <= seen.len() + 2 * AROUND);
            // It is settled then
            assert_eq!(other_rows(&built, &seen, count), None);
        };
        // Down at two rows a frame, a jump to the end and one back to the top
        for frame in 0..300 {
            look(frame as f32 * 112.0);
        }
        look(700.0 * 56.0 - 900.0);
        look(0.0);
        assert!(changes < 80, "{changes}");
    }
}

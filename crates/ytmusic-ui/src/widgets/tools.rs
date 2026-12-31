//! What stands above a list: in one line with the last thing at its right end, and in more lines where
//! there is no room.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse};

pub fn tools<'a, Message: 'a>(parts: Vec<Element<'a, Message>>, gap: f32) -> Element<'a, Message> {
    Element::new(Tools { parts, gap })
}

struct Tools<'a, Message> {
    parts: Vec<Element<'a, Message>>,
    gap: f32,
}

/// Where things of these sizes go in `width`, and how high they are together.
fn places(sizes: &[Size], gap: f32, width: f32) -> (Vec<Point>, f32) {
    let mut places: Vec<Point> = Vec::with_capacity(sizes.len());
    let (mut x, mut y, mut first) = (0.0, 0.0, 0);
    let height = |line: &[Size]| line.iter().map(|size| size.height).fold(0.0, f32::max);
    for (place, size) in sizes.iter().enumerate() {
        if place > first && x + size.width > width {
            y += height(&sizes[first..place]) + gap;
            (x, first) = (0.0, place);
        }
        places.push(Point::new(x, y));
        x += size.width + gap;
        if place + 1 == sizes.len() {
            places[place].x = (width - size.width).max(0.0);
        }
        // All of a line have the same middle
        let line = height(&sizes[first..=place]);
        for (place, size) in places[first..].iter_mut().zip(&sizes[first..]) {
            place.y = y + (line - size.height) / 2.0;
        }
    }
    (places, y + height(&sizes[first..]))
}

impl<Message> Widget<Message, Theme, Renderer> for Tools<'_, Message> {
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
        let free = layout::Limits::new(Size::ZERO, limits.max());
        let parts = self.parts.iter_mut().zip(&mut tree.children);
        let nodes: Vec<layout::Node> = parts
            .map(|(part, tree)| part.as_widget_mut().layout(tree, renderer, &free))
            .collect();
        let sizes: Vec<Size> = nodes.iter().map(layout::Node::size).collect();
        let (places, height) = places(&sizes, self.gap, width);
        let nodes = nodes.into_iter().zip(places);
        layout::Node::with_children(
            Size::new(width, height),
            nodes.map(|(node, place)| node.move_to(place)).collect(),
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
            let parts = self.parts.iter_mut().zip(&mut tree.children);
            for ((part, tree), layout) in parts.zip(layout.children()) {
                part.as_widget_mut()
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
        let parts = self.parts.iter_mut().zip(&mut tree.children);
        for ((part, tree), layout) in parts.zip(layout.children()) {
            part.as_widget_mut().update(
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
        let parts = self.parts.iter().zip(&tree.children);
        parts
            .zip(layout.children())
            .map(|((part, tree), layout)| {
                part.as_widget()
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
        let parts = self.parts.iter().zip(&tree.children);
        for ((part, tree), layout) in parts.zip(layout.children()) {
            part.as_widget()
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
            &mut self.parts,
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

    const PARTS: [Size; 3] = [
        Size::new(430.0, 36.0),
        Size::new(140.0, 36.0),
        Size::new(200.0, 38.0),
    ];

    #[test]
    fn the_last_thing_is_at_the_right() {
        let (places, height) = places(&PARTS, 10.0, 900.0);
        let expected = [(0.0, 1.0), (440.0, 1.0), (700.0, 0.0)];
        assert_eq!(places, expected.map(|(x, y)| Point::new(x, y)));
        assert_eq!(height, 38.0);
    }

    #[test]
    fn what_has_no_room_goes_below() {
        let (two, height) = places(&PARTS, 10.0, 600.0);
        let expected = [(0.0, 0.0), (440.0, 0.0), (400.0, 46.0)];
        assert_eq!(two, expected.map(|(x, y)| Point::new(x, y)));
        assert_eq!(height, 84.0);

        let (three, _) = places(&PARTS, 10.0, 380.0);
        let expected = [(0.0, 0.0), (0.0, 47.0), (180.0, 46.0)];
        assert_eq!(three, expected.map(|(x, y)| Point::new(x, y)));
    }
}

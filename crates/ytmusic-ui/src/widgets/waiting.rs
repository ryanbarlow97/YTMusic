//! A mark that turns into a spinner while something is waited for, as in Electron's player.

use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, renderer};
use iced::time::{Duration, Instant};
use iced::widget::canvas::{Frame, LineCap, Path, Stroke, path};
use iced::{
    Color, Element, Event, Length, Point, Radians, Rectangle, Renderer, Size, Theme, Vector, mouse,
    window,
};

/// Shorter waits are not worth showing.
const PATIENCE: Duration = Duration::from_millis(280);
const TURN: f32 = 0.9;

pub fn while_waiting<'a, Message: 'a>(
    mark: impl Into<Element<'a, Message>>,
    waiting: bool,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    Element::new(Waiting {
        mark: mark.into(),
        waiting,
        size,
        color,
    })
}

struct Waiting<'a, Message> {
    mark: Element<'a, Message>,
    waiting: bool,
    size: f32,
    color: Color,
}

#[derive(Debug, Default)]
struct State {
    since: Option<Instant>,
    /// How far it has turned, once it shows.
    turned: Option<f32>,
}

impl State {
    fn at(&mut self, now: Instant) {
        let waited = now.saturating_duration_since(*self.since.get_or_insert(now));
        self.turned = waited
            .checked_sub(PATIENCE)
            .map(|shown| (shown.as_secs_f32() / TURN).fract());
    }
}

/// Phosphor's bold `circle-notch`: a ring that is open by 49 degrees at the top.
fn notched_ring(size: f32) -> Path {
    let half_gap = 24.4_f32.to_radians();
    let top = -std::f32::consts::FRAC_PI_2;
    Path::new(|path| {
        path.arc(path::Arc {
            center: Point::ORIGIN,
            radius: size * 0.375,
            start_angle: Radians(top + half_gap),
            end_angle: Radians(top + std::f32::consts::TAU - half_gap),
        });
    })
}

impl<Message> Widget<Message, Theme, Renderer> for Waiting<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.mark)]
    }

    fn diff(&self, tree: &mut Tree) {
        if !self.waiting {
            *tree.state.downcast_mut::<State>() = State::default();
        }
        tree.diff_children(std::slice::from_ref(&self.mark));
    }

    fn size(&self) -> Size<Length> {
        self.mark.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mark = self.mark.as_widget_mut();
        mark.layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let mark = self.mark.as_widget_mut();
        mark.operate(&mut tree.children[0], layout, renderer, operation);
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
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && self.waiting
            && layout.bounds().intersects(viewport)
        {
            tree.state.downcast_mut::<State>().at(*now);
            shell.request_redraw();
        }
        self.mark.as_widget_mut().update(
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
        let Some(turned) = tree.state.downcast_ref::<State>().turned else {
            let mark = self.mark.as_widget();
            mark.draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            return;
        };
        let middle = layout.bounds().center();
        let size = self.size;
        let mut frame = Frame::new(renderer, Size::new(size, size));
        frame.translate(Vector::new(size / 2.0, size / 2.0));
        frame.rotate(Radians(turned * std::f32::consts::TAU));
        frame.stroke(
            &notched_ring(size),
            Stroke::default()
                .with_color(self.color)
                .with_width(size * 24.0 / 256.0)
                .with_line_cap(LineCap::Round),
        );
        let ring = frame.into_geometry();
        let corner = Vector::new(middle.x - size / 2.0, middle.y - size / 2.0);
        renderer.with_translation(corner, |renderer| renderer.draw_geometry(ring));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_wait_shows() {
        let start = Instant::now();
        let mut state = State::default();
        state.at(start);
        state.at(start + Duration::from_millis(200));
        assert_eq!(state.turned, None);
        state.at(start + PATIENCE + Duration::from_millis(450));
        assert!((state.turned.unwrap() - 0.5).abs() < 0.01);
    }
}

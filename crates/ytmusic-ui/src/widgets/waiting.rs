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
        patience: PATIENCE,
        size,
        color,
    })
}

pub fn spinner<'a, Message: 'a>(size: f32, color: Color) -> Element<'a, Message> {
    Element::new(Waiting {
        mark: iced::widget::space().width(size).height(size).into(),
        waiting: true,
        patience: Duration::ZERO,
        size,
        color,
    })
}

/// Shows `content` only after a moment, so that nothing flashes up when what it stands for is there soon.
pub fn late<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Late {
        content: content.into(),
    })
}

struct Late<'a, Message> {
    content: Element<'a, Message>,
}

struct Waiting<'a, Message> {
    mark: Element<'a, Message>,
    waiting: bool,
    patience: Duration,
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
    fn at(&mut self, now: Instant, patience: Duration) {
        let waited = now.saturating_duration_since(*self.since.get_or_insert(now));
        self.turned = waited
            .checked_sub(patience)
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
            tree.state.downcast_mut::<State>().at(*now, self.patience);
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

const LATE: Duration = Duration::from_millis(350);

#[derive(Debug, Default)]
struct Since(Option<Instant>, bool);

/// For things that are only looked at.
impl<Message> Widget<Message, Theme, Renderer> for Late<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Since>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Since::default())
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

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let content = self.content.as_widget_mut();
        content.layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let since = tree.state.downcast_mut::<Since>();
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && !since.1
        {
            let shows = *since.0.get_or_insert(*now) + LATE;
            since.1 = *now >= shows;
            shell.request_redraw_at(window::RedrawRequest::At(shows));
        }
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
        if tree.state.downcast_ref::<Since>().1 {
            let content = self.content.as_widget();
            let tree = &tree.children[0];
            content.draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_wait_shows() {
        let start = Instant::now();
        let mut state = State::default();
        state.at(start, PATIENCE);
        state.at(start + Duration::from_millis(200), PATIENCE);
        assert_eq!(state.turned, None);
        state.at(start + PATIENCE + Duration::from_millis(450), PATIENCE);
        assert!((state.turned.unwrap() - 0.5).abs() < 0.01);
    }
}

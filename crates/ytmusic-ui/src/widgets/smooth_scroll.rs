//! Glides after a turn of the mouse wheel, as Electron did.
//!
//! Iced moves what scrolls by a whole notch within one frame. This takes the same way Chromium does
//! (`cc/animation/scroll_offset_animation_curve.cc`). Touchpads report every small move themselves, so
//! those are followed as they come.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::time::Instant;
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, window};

/// How far one notch goes in Chromium. In iced it is 60.
const NOTCH: f32 = 120.0;

/// How near to an edge something is dragged for the list to move, and how fast it does, in px a second.
const EDGE: f32 = 36.0;
const PULL: f32 = 420.0;

/// Wraps something that scrolls.
pub fn smooth<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    pulled(content, false, 0.0)
}

/// Also scrolls while `is_dragging` near its upper and lower edge, of which `covered` lies under something.
pub fn pulled<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    is_dragging: bool,
    covered: f32,
) -> Element<'a, Message> {
    Element::new(SmoothScroll {
        content: content.into(),
        covered: is_dragging.then_some(covered),
    })
}

struct SmoothScroll<'a, Message> {
    content: Element<'a, Message>,
    /// How much of the bottom is, if something is being dragged.
    covered: Option<f32>,
}

/// Which way to scroll for something dragged at `y` in a list this high.
fn pull(y: f32, height: f32, covered: f32) -> f32 {
    let seen = height - covered;
    let edge = EDGE.min(seen / 4.0);
    if y < edge {
        -PULL
    } else if y > seen - edge {
        PULL
    } else {
        0.0
    }
}

/// The way from one place to another.
#[derive(Debug, Clone, Copy)]
struct Curve {
    from: Vector,
    to: Vector,
    start: Instant,
    seconds: f32,
    /// How fast it sets off, as a share of the average speed.
    slope: f32,
}

/// The longer side of a move.
fn main_axis(delta: Vector) -> f32 {
    if delta.x.abs() > delta.y.abs() {
        delta.x
    } else {
        delta.y
    }
}

/// 0.2 s for up to one notch, down to 0.1 s for four of them.
fn seconds_for(delta: f32) -> f32 {
    (12.0 - (delta.abs() - 120.0) / 60.0).clamp(6.0, 12.0) / 60.0
}

/// `ease-in-out` that sets off with `slope`: how far along it is, and how steep, at a share of the time.
pub(super) fn ease(slope: f32, at: f32) -> (f32, f32) {
    const X1: f32 = 0.42;
    const X2: f32 = 0.58;
    let y1 = X1 * slope;
    let point = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let steep = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * a + 6.0 * u * t * (b - a) + 3.0 * t * t * (1.0 - b)
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if point(X1, X2, middle) < at {
            low = middle;
        } else {
            high = middle;
        }
    }
    let t = (low + high) / 2.0;
    (point(y1, 1.0, t), steep(y1, 1.0, t) / steep(X1, X2, t))
}

impl Curve {
    fn new(from: Vector, to: Vector, start: Instant) -> Self {
        Self {
            from,
            to,
            start,
            seconds: seconds_for(main_axis(to - from)),
            slope: 0.0,
        }
    }

    fn share(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.start).as_secs_f32() / self.seconds
    }

    fn is_over(&self, now: Instant) -> bool {
        self.share(now) >= 1.0
    }

    fn at(&self, now: Instant) -> Vector {
        let share = self.share(now);
        if share >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * ease(self.slope, share.max(0.0)).0
    }

    /// Goes on to `to` without a change of speed.
    fn lead_to(&mut self, to: Vector, now: Instant) {
        if self.is_over(now) {
            *self = Self::new(self.to, to, now);
            return;
        }
        let from = self.at(now);
        let left = main_axis(to - from);
        if left.abs() < 0.01 {
            *self = Self::new(to, to, now);
            return;
        }
        let speed =
            ease(self.slope, self.share(now)).1 * main_axis(self.to - self.from) / self.seconds;
        let mut seconds = seconds_for(left);
        // A short rest at high speed would swing back
        let enough = left / speed * 2.5;
        if enough.is_finite() && enough > 0.0 {
            seconds = seconds.min(enough);
        }
        *self = Self {
            from,
            to,
            start: now,
            seconds,
            slope: (speed * seconds / left).clamp(-1000.0, 1000.0),
        };
    }
}

/// Where the wheel leads from `from`, when a notch moves iced by `moved`.
fn notch_further(from: Vector, moved: Vector, notches: f32, reach: Vector) -> Vector {
    let along = |from: f32, moved: f32, reach: f32| {
        if moved == 0.0 {
            from
        } else {
            (from + moved.signum() * notches * NOTCH).clamp(0.0, reach)
        }
    };
    Vector::new(
        along(from.x, moved.x, reach.x),
        along(from.y, moved.y, reach.y),
    )
}

#[derive(Debug, Default)]
struct State {
    glide: Option<Glide>,
    /// When it was pulled along last, and to where.
    pulled: Option<(Instant, f32)>,
}

#[derive(Debug, Clone, Copy)]
struct Glide {
    curve: Curve,
    /// Where it was put last. Found anywhere else, something else has moved it.
    left_at: Vector,
}

#[derive(Debug, Clone, Copy)]
struct Place {
    offset: Vector,
    reach: Vector,
}

/// Reads where the content is, after moving it if asked to.
struct Reading {
    to: Option<Vector>,
    place: Option<Place>,
}

impl Operation for Reading {
    // What scrolls inside of it has a glide of its own
    fn traverse(&mut self, _operate: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        let reach = Vector::new(
            (content.width - bounds.width).max(0.0),
            (content.height - bounds.height).max(0.0),
        );
        let mut offset = translation;
        if let Some(to) = self.to {
            // Whole pixels, or the text would be drawn differently once it stops
            offset = Vector::new(
                to.x.clamp(0.0, reach.x).round(),
                to.y.clamp(0.0, reach.y).round(),
            );
            state.scroll_to(AbsoluteOffset {
                x: Some(offset.x),
                y: Some(offset.y),
            });
        }
        self.place = Some(Place { offset, reach });
    }
}

impl<Message> SmoothScroll<'_, Message> {
    fn read(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        to: Option<Vector>,
    ) -> Option<Place> {
        let mut reading = Reading { to, place: None };
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, &mut reading);
        reading.place
    }
}

impl<Message> Widget<Message, Theme, Renderer> for SmoothScroll<'_, Message> {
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
        let content = &mut tree.children[0];
        let speed = self.covered.map_or(0.0, |covered| {
            let bounds = layout.bounds();
            let at = cursor.land().position_over(bounds);
            at.map_or(0.0, |at| pull(at.y - bounds.y, bounds.height, covered))
        });
        if speed == 0.0 {
            state.pulled = None;
        } else if let Event::Window(window::Event::RedrawRequested(now)) = event {
            if let Some(place) = self.read(content, layout, renderer, None) {
                let (last, from) = state.pulled.unwrap_or((*now, place.offset.y));
                let seconds = now.saturating_duration_since(last).as_secs_f32().min(0.05);
                let to = (from + speed * seconds).clamp(0.0, place.reach.y);
                self.read(
                    content,
                    layout,
                    renderer,
                    Some(Vector::new(place.offset.x, to)),
                );
                state.pulled = Some((*now, to));
                state.glide = None;
                if to > 0.0 && speed < 0.0 || to < place.reach.y && speed > 0.0 {
                    shell.request_redraw();
                }
            }
        } else if state.pulled.is_none() {
            shell.request_redraw();
        }
        let mut before = None;
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(layout.bounds()) =>
            {
                match delta {
                    mouse::ScrollDelta::Lines { x, y } => {
                        let notches = x.abs().max(y.abs());
                        before = self
                            .read(content, layout, renderer, None)
                            .map(|place| (place, notches));
                    }
                    mouse::ScrollDelta::Pixels { .. } => state.glide = None,
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some(glide) = state.glide.take()
                    && let Some(place) = self.read(content, layout, renderer, None)
                    && place.offset == glide.left_at
                {
                    let to = glide.curve.at(*now);
                    let place = self.read(content, layout, renderer, Some(to));
                    if !glide.curve.is_over(*now)
                        && let Some(place) = place
                    {
                        state.glide = Some(Glide {
                            left_at: place.offset,
                            ..glide
                        });
                        shell.request_redraw();
                    }
                }
            }
            _ => {}
        }

        self.content.as_widget_mut().update(
            content, event, layout, cursor, renderer, clipboard, shell, viewport,
        );

        // Iced knows best what a notch does here, so it moves first and is then led there from where it was
        if let Some((before, notches)) = before
            && let Some(after) = self.read(content, layout, renderer, None)
            && after.offset != before.offset
        {
            let now = Instant::now();
            let glide = state.glide.filter(|glide| glide.left_at == before.offset);
            let from = glide.map_or(before.offset, |glide| glide.curve.to);
            let to = notch_further(from, after.offset - before.offset, notches, before.reach);
            let curve = match glide {
                Some(mut glide) => {
                    glide.curve.lead_to(to, now);
                    glide.curve
                }
                None => Curve::new(before.offset, to, now),
            };
            let place = self.read(content, layout, renderer, Some(before.offset));
            state.glide = place.map(|place| Glide {
                curve,
                left_at: place.offset,
            });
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::time::Duration;

    const REACH: Vector = Vector::new(0.0, 1500.0);

    fn down(y: f32) -> Vector {
        Vector::new(0.0, y)
    }

    fn after(start: Instant, millis: f32) -> Instant {
        start + Duration::from_secs_f32(millis / 1000.0)
    }

    #[test]
    fn a_list_moves_only_near_its_edges() {
        assert_eq!(pull(5.0, 500.0, 90.0), -PULL);
        assert_eq!(pull(200.0, 500.0, 90.0), 0.0);
        assert_eq!(pull(370.0, 500.0, 90.0), 0.0);
        assert_eq!(pull(380.0, 500.0, 90.0), PULL);
        assert_eq!(pull(499.0, 500.0, 90.0), PULL);
        // A low one keeps room to rest in
        assert_eq!(pull(35.0, 160.0, 90.0), 0.0);
    }

    #[test]
    fn one_notch_goes_as_in_electron() {
        // Recorded in the Electron app in every frame, the first one 37.7 ms after the notch
        let recorded = [7.0, 17.0, 30.0, 47.0, 65.0, 82.0, 97.0, 109.0, 116.0, 120.0];
        let start = Instant::now();
        let curve = Curve::new(down(0.0), down(120.0), start);
        for (frame, place) in recorded.into_iter().enumerate() {
            let now = after(start, 37.7 + frame as f32 * 16.667);
            let y = curve.at(now).y;
            assert!((y - place).abs() < 2.0, "frame {frame}: {y} and {place}");
        }
        assert!(curve.is_over(after(start, 201.0)));
    }

    #[test]
    fn more_notches_keep_the_speed_and_never_turn_back() {
        let start = Instant::now();
        let mut curve = Curve::new(down(0.0), down(120.0), start);
        let mut places = Vec::new();
        for ms in 0..700 {
            let now = after(start, ms as f32);
            if ms % 40 == 0 && (1..10).contains(&(ms / 40)) {
                let to = curve.to + down(120.0);
                curve.lead_to(to, now);
            }
            places.push(curve.at(now).y);
        }
        assert_eq!(*places.last().unwrap(), 1200.0);
        let steps: Vec<f32> = places.windows(2).map(|two| two[1] - two[0]).collect();
        assert!(steps.iter().all(|step| (-0.01..12.0).contains(step)));
        // No jolt between one millisecond and the next
        assert!(steps.windows(2).all(|two| (two[1] - two[0]).abs() < 0.8));
    }

    #[test]
    fn turning_back_arrives_where_it_should() {
        let start = Instant::now();
        let mut curve = Curve::new(down(0.0), down(480.0), start);
        let turn = after(start, 50.0);
        let to = notch_further(curve.to, down(-10.0), 1.0, REACH);
        assert_eq!(to, down(360.0));
        curve.lead_to(to, turn);
        assert_eq!(curve.at(after(start, 400.0)), to);
    }

    #[test]
    fn a_notch_stays_within_reach() {
        assert_eq!(
            notch_further(down(0.0), down(60.0), 1.0, REACH),
            down(120.0)
        );
        assert_eq!(notch_further(down(1450.0), down(50.0), 1.0, REACH), REACH);
        assert_eq!(
            notch_further(down(100.0), down(-60.0), 2.0, REACH),
            down(0.0)
        );
        let across = Vector::new(900.0, 0.0);
        let right = Vector::new(60.0, 0.0);
        assert_eq!(
            notch_further(Vector::ZERO, right, 1.0, across),
            Vector::new(120.0, 0.0)
        );
    }
}

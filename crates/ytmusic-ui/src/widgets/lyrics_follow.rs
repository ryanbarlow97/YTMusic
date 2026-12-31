//! Keeps the line being sung in one place, as in Electron's `LyricsView.vue`.
//!
//! Where a line is depends on how the ones before it wrap, so this reads it from the layout.

use std::hash::{DefaultHasher, Hash, Hasher};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::time::{Duration, Instant};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, touch, window,
};

use super::page_scroll::scrolled;
use crate::state::LyricsState;

/// How long the list is left alone after someone scrolled or pressed it.
const READING: Duration = Duration::from_millis(3500);
/// Strength of a spring that does not overshoot.
const PULL: f32 = 10.0;
const LONGEST_STEP: f32 = 0.05;

/// What to follow in a list of lines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Follow {
    /// The line being sung, or the top of the list before the first one.
    line: Option<usize>,
    /// Where its middle belongs, as a share of the height.
    place: f32,
    /// Stands still while lines are being picked.
    still: bool,
    /// Tells one song's lyrics from another's.
    lyrics: u64,
    recalled: u64,
}

impl Follow {
    pub fn new(state: &LyricsState, line: Option<usize>, place: f32) -> Self {
        let mut lyrics = DefaultHasher::new();
        state.video_id.hash(&mut lyrics);
        for line in state.lyrics.iter().flat_map(|lyrics| &lyrics.lines) {
            line.start_secs.to_bits().hash(&mut lyrics);
        }
        Self {
            line,
            place,
            still: state.card_picker_open || state.lining_up,
            lyrics: lyrics.finish(),
            recalled: state.recalled,
        }
    }
}

/// Wraps a [`scrollable`](iced::widget::scrollable) around a column whose first children are the lines.
pub fn lyrics_follow<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    follow: Follow,
) -> Element<'a, Message> {
    Element::new(LyricsFollow {
        content: content.into(),
        follow,
    })
}

struct LyricsFollow<'a, Message> {
    content: Element<'a, Message>,
    follow: Follow,
}

#[derive(Debug, Default)]
struct State {
    /// The lyrics and the size they were last shown in.
    shown: Option<(u64, Size)>,
    recalled: u64,
    reading_until: Option<Instant>,
    glide: Option<Glide>,
}

/// Moves something that scrolls to where it belongs.
#[derive(Debug, Clone, Copy)]
pub(super) struct Glide {
    place: f32,
    speed: f32,
    last: Instant,
}

impl Glide {
    pub(super) const fn new(place: f32, now: Instant) -> Self {
        Self {
            place,
            speed: 0.0,
            last: now,
        }
    }

    /// Moves on to `now` and says where the list is then. The speed carries over when the target changes.
    pub(super) fn step(&mut self, target: f32, now: Instant) -> f32 {
        let passed = now
            .saturating_duration_since(self.last)
            .as_secs_f32()
            .min(LONGEST_STEP);
        self.last = now;
        let off = self.place - target;
        let push = (self.speed + PULL * off) * passed;
        let left = (-PULL * passed).exp();
        self.place = target + (off + push) * left;
        self.speed = (self.speed - PULL * push) * left;
        self.place
    }

    pub(super) fn is_there(&self, target: f32) -> bool {
        (self.place - target).abs() < 0.5
    }
}

/// How far to scroll for the middle of `line` to be at `place`. Whole pixels, or the text would be drawn
/// differently once it stops.
fn target(line: Option<Rectangle>, view: Rectangle, reach: f32, place: f32) -> f32 {
    line.map_or(0.0, |line| {
        line.y - view.y + line.height / 2.0 - view.height * place
    })
    .clamp(0.0, reach)
    .round()
}

impl<Message> LyricsFollow<'_, Message> {
    fn follow(
        &mut self,
        state: &mut State,
        content: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        now: Instant,
        shell: &mut Shell<'_, Message>,
    ) {
        let follow = self.follow;
        let Some(page) = scrolled(&mut self.content, content, layout, renderer, None) else {
            return;
        };
        let shown = (follow.lyrics, page.bounds.size());
        let new_lyrics = state
            .shown
            .is_none_or(|(lyrics, _)| lyrics != follow.lyrics);
        let jump = state.shown != Some(shown);
        state.shown = Some(shown);
        if new_lyrics || state.recalled != follow.recalled {
            state.recalled = follow.recalled;
            state.reading_until = None;
        }

        if let Some(until) = state.reading_until {
            if now < until {
                shell.request_redraw_at(until);
                return;
            }
            state.reading_until = None;
        }
        if follow.still {
            state.glide = None;
            return;
        }

        let line = follow.line.and_then(|line| {
            let lines = layout.children().next()?;
            Some(lines.children().nth(line)?.bounds())
        });
        let target = target(line, page.bounds, page.reach, follow.place);
        let to = if jump {
            state.glide = None;
            target
        } else {
            if state.glide.is_none() && (page.offset - target).abs() < 0.5 {
                return;
            }
            let glide = state.glide.get_or_insert(Glide::new(page.offset, now));
            let place = glide.step(target, now);
            if glide.is_there(target) {
                state.glide = None;
                target
            } else {
                shell.request_redraw();
                place
            }
        };
        scrolled(&mut self.content, content, layout, renderer, Some(to));
    }
}

impl<Message> Widget<Message, Theme, Renderer> for LyricsFollow<'_, Message> {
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
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { .. } | mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if cursor.is_over(layout.bounds()) =>
            {
                state.reading_until = Some(Instant::now() + READING);
                state.glide = None;
                shell.request_redraw();
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                self.follow(state, content, layout, renderer, *now, shell);
            }
            _ => {}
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    const VIEW: Rectangle = Rectangle {
        x: 1200.0,
        y: 100.0,
        width: 340.0,
        height: 800.0,
    };

    fn line(y: f32, height: f32) -> Option<Rectangle> {
        Some(Rectangle::new(
            Point::new(1220.0, VIEW.y + y),
            Size::new(300.0, height),
        ))
    }

    #[test]
    fn middle_of_the_line_goes_to_its_place() {
        // One row or three, its middle ends up 272 px down
        for height in [47.5, 106.5] {
            let to = target(line(2000.0, height), VIEW, 5000.0, 0.34);
            assert!((2000.0 + height / 2.0 - to - 272.0).abs() <= 0.5);
            assert_eq!(to, to.round());
        }
    }

    #[test]
    fn stays_within_the_list() {
        assert_eq!(target(line(8.0, 47.5), VIEW, 5000.0, 0.34), 0.0);
        assert_eq!(target(line(6000.0, 47.5), VIEW, 5000.0, 0.34), 5000.0);
        assert_eq!(target(None, VIEW, 5000.0, 0.34), 0.0);
    }

    #[test]
    fn glide_arrives_without_overshooting() {
        let start = Instant::now();
        let mut glide = Glide::new(0.0, start);
        let mut before = 0.0;
        for frame in 1..=120 {
            let now = start + Duration::from_micros(16_667 * frame);
            let place = glide.step(300.0, now);
            assert!((before..=300.0).contains(&place), "{before} then {place}");
            before = place;
        }
        assert!(glide.is_there(300.0));
    }

    #[test]
    fn glide_keeps_its_speed_when_the_next_line_comes_early() {
        let start = Instant::now();
        let at = |frame: u64| start + Duration::from_micros(16_667 * frame);
        let mut glide = Glide::new(0.0, start);
        let mut places = vec![0.0];
        for frame in 1..=20 {
            let to = if frame <= 10 { 100.0 } else { 160.0 };
            places.push(glide.step(to, at(frame)));
        }
        let before = places[10] - places[9];
        let after = places[11] - places[10];
        assert!(after > before * 0.8, "{before} then {after}");
    }
}

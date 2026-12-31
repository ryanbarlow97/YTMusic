//! The page and its scrollbar, as in Electron's `PageFrame.vue`.
//!
//! Iced draws a scrollbar over the full height of what scrolls, which puts it into the rounded corners
//! of the pane and under the player. This one keeps clear of both and fades in while the pointer is
//! over the page.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::time::{Duration, Instant};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, touch, window,
};

use std::cell::RefCell;
use std::collections::HashMap;

use crate::theme::Palette;

/// Room above the thumb, and between it and what covers the end of the page.
const GAP: f32 = 8.0;
const EDGE: f32 = 4.0;
const WIDTH: f32 = 6.0;
const SHORTEST: f32 = 40.0;
/// From here on, what comes next is loaded.
const NEAR_THE_END: f32 = 1400.0;
/// Asked for again after this long, in case it did not come.
const PATIENCE: Duration = Duration::from_secs(1);
const FADE: Duration = Duration::from_millis(200);

/// The part of a page that a bar takes the place of once it is scrolled away.
pub const HEAD_ID: &str = "ytmusic-page-head";

/// How far each page of the history was scrolled.
#[derive(Debug, Default, Clone)]
pub struct Places {
    /// The page on screen. Another one starts at the top, or where it was left.
    pub page: u64,
    left_at: RefCell<HashMap<u64, f32>>,
}

impl Places {
    fn left_at(&self) -> f32 {
        self.left_at
            .borrow()
            .get(&self.page)
            .copied()
            .unwrap_or(0.0)
    }

    fn leave_at(&self, offset: f32) {
        self.left_at.borrow_mut().insert(self.page, offset);
    }

    /// Forgets the pages that are not in the history any more.
    pub fn keep(&mut self, known: impl Fn(u64) -> bool) {
        self.left_at.get_mut().retain(|page, _| known(*page));
    }
}

/// Wraps a [`scrollable`](iced::widget::scrollable) whose own scrollbar is hidden. `covered` is how much
/// of its lower end lies under the player.
pub fn page_scroll<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    covered: f32,
    places: &'a Places,
    on_end: Message,
    on_away: impl Fn(bool) -> Message + 'a,
    palette: Palette,
) -> Element<'a, Message> {
    Element::new(PageScroll {
        content: content.into(),
        covered,
        places,
        on_end,
        on_away: Box::new(on_away),
        rest: palette.ink.scale_alpha(0.34),
        lit: palette.ink.scale_alpha(0.60),
    })
}

struct PageScroll<'a, Message> {
    content: Element<'a, Message>,
    covered: f32,
    places: &'a Places,
    /// For when there is not much left below.
    on_end: Message,
    /// Whether what is called [`HEAD_ID`] has left at the top.
    on_away: Box<dyn Fn(bool) -> Message + 'a>,
    rest: Color,
    lit: Color,
}

#[derive(Debug, Default)]
struct State {
    page: Option<Page>,
    /// Which one of the history it is.
    shows: Option<u64>,
    /// Where it was left, until it is tall enough to be there again.
    back_to: Option<f32>,
    /// Where the head of the page ends, if it has one.
    head_end: Option<f32>,
    is_away: bool,
    /// How far the page went when more was asked for, and when that was.
    asked: Option<(f32, Instant)>,
    /// Where on the thumb it is held.
    held: Option<f32>,
    over_thumb: bool,
    shown: f32,
    last_frame: Option<Instant>,
}

/// What is known about the page at the moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Page {
    pub(super) bounds: Rectangle,
    /// How far it can scroll, and how far it has.
    pub(super) reach: f32,
    pub(super) offset: f32,
}

impl Page {
    /// The thumb and how far it can travel, or nothing if the page fits.
    fn thumb(&self, covered: f32) -> Option<(Rectangle, f32)> {
        let height = self.bounds.height;
        let rail = height - covered - 2.0 * GAP;
        let share = height / (height + self.reach);
        if share >= 0.995 || rail <= SHORTEST {
            return None;
        }
        let size = (rail * share).max(SHORTEST);
        let run = rail - size;
        let thumb = Rectangle {
            x: self.bounds.x + self.bounds.width - EDGE - WIDTH,
            y: self.bounds.y + GAP + run * (self.offset / self.reach).clamp(0.0, 1.0),
            width: WIDTH,
            height: size,
        };
        Some((thumb, run))
    }
}

/// Easier to hit than to see.
fn target(thumb: Rectangle) -> Rectangle {
    Rectangle {
        x: thumb.x - EDGE,
        width: WIDTH + 2.0 * EDGE,
        ..thumb
    }
}

/// Reads where the page is, after moving it if asked to.
struct Reading {
    to: Option<f32>,
    page: Option<Page>,
}

impl Operation for Reading {
    // The first thing to scroll is the page itself, and what is in it does not matter
    fn traverse(&mut self, _operate: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        let reach = (content.height - bounds.height).max(0.0);
        let mut offset = translation.y;
        if let Some(to) = self.to {
            offset = to.clamp(0.0, reach);
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(offset),
            });
        }
        self.page = Some(Page {
            bounds,
            reach,
            offset,
        });
    }
}

/// Looks for the head of the page.
#[derive(Default)]
struct FindHead(Option<f32>);

impl Operation for FindHead {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if self.0.is_none() {
            operate(self);
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(HEAD_ID)) {
            self.0 = Some(bounds.y + bounds.height);
        }
    }
}

/// Where the scrollable `content` is, after moving it if asked to.
pub(super) fn scrolled<Message>(
    content: &mut Element<'_, Message>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    to: Option<f32>,
) -> Option<Page> {
    let mut reading = Reading { to, page: None };
    content
        .as_widget_mut()
        .operate(tree, layout, renderer, &mut reading);
    reading.page
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for PageScroll<'_, Message> {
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
        let content = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);

        // Before it is drawn, so that it is never seen anywhere else
        let state = tree.state.downcast_mut::<State>();
        if state.shows != Some(self.places.page) {
            state.shows = Some(self.places.page);
            state.back_to = Some(self.places.left_at());
            state.asked = None;
            state.is_away = false;
        }
        if let Some(place) = state.back_to {
            let page = scrolled(
                &mut self.content,
                &mut tree.children[0],
                Layout::new(&content),
                renderer,
                Some(place),
            );
            if page.is_some_and(|page| page.reach >= place) {
                state.back_to = None;
            }
        }
        let mut head = FindHead::default();
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            Layout::new(&content),
            renderer,
            &mut head,
        );
        state.head_end = head.0;
        layout::Node::with_children(content.size(), vec![content])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let Some(inner) = layout.children().next() else {
            return;
        };
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], inner, renderer, operation);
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
        let Some(inner) = layout.children().next() else {
            return;
        };
        let covered = self.covered;
        let state = tree.state.downcast_mut::<State>();
        let content = &mut tree.children[0];

        let page = scrolled(&mut self.content, content, inner, renderer, None);
        let thumb = page.and_then(|page| page.thumb(covered));
        if matches!(
            event,
            Event::Mouse(
                mouse::Event::WheelScrolled { .. }
                    | mouse::Event::ButtonPressed(mouse::Button::Left)
            ) | Event::Touch(touch::Event::FingerPressed { .. })
        ) && cursor.is_over(layout.bounds())
        {
            state.back_to = None;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if let Some((thumb, _)) = thumb
                    && let Some(at) = cursor.position_over(target(thumb))
                {
                    state.held = Some(at.y - thumb.y);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Touch(touch::Event::FingerMoved { .. }) => {
                if let Some(held) = state.held
                    && let Some((page, (_, run))) = page.zip(thumb)
                    && let Some(at) = cursor.land().position()
                    && run > 0.0
                {
                    let along = (at.y - held - page.bounds.y - GAP) / run;
                    scrolled(
                        &mut self.content,
                        content,
                        inner,
                        renderer,
                        Some(along * page.reach),
                    );
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. })
            | Event::Window(window::Event::Unfocused)
                if state.held.take().is_some() =>
            {
                shell.request_redraw();
            }
            _ => {}
        }

        if !shell.is_event_captured() {
            // The rows under the thumb stay as they are while the pointer is on it, but the wheel still works
            let on_thumb = thumb.is_some_and(|(thumb, _)| cursor.is_over(target(thumb)));
            let wheel = matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. }));
            let cursor = if (on_thumb || state.held.is_some()) && !wheel {
                cursor.levitate()
            } else {
                cursor
            };
            self.content.as_widget_mut().update(
                content, event, inner, cursor, renderer, clipboard, shell, viewport,
            );
        }

        let page = scrolled(&mut self.content, content, inner, renderer, None);
        let over_thumb = page
            .and_then(|page| page.thumb(covered))
            .is_some_and(|(thumb, _)| cursor.is_over(target(thumb)));
        if page != state.page
            && let Some(page) = page
            && page.offset > page.reach - NEAR_THE_END
            && state
                .asked
                .is_none_or(|(reach, at)| reach != page.reach || at.elapsed() > PATIENCE)
        {
            state.asked = Some((page.reach, Instant::now()));
            shell.publish(self.on_end.clone());
        }
        if let Some(page) = page
            && state.back_to.is_none()
        {
            self.places.leave_at(page.offset);
        }
        let head = page.zip(state.head_end);
        let is_away = head.is_some_and(|(page, end)| page.offset >= end);
        if is_away != state.is_away {
            state.is_away = is_away;
            shell.publish((self.on_away)(is_away));
        }
        if page != state.page || over_thumb != state.over_thumb {
            state.page = page;
            state.over_thumb = over_thumb;
            shell.request_redraw();
        }

        let goal = if state.held.is_some() || cursor.is_over(layout.bounds()) {
            1.0
        } else {
            0.0
        };
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let passed = state
                .last_frame
                .map_or(0.0, |last| now.duration_since(last).as_secs_f32());
            let step = passed / FADE.as_secs_f32();
            state.shown += (goal - state.shown).clamp(-step, step);
            state.last_frame = (state.shown != goal).then_some(*now);
        }
        if state.shown != goal {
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
        let state = tree.state.downcast_ref::<State>();
        if state.held.is_some() || state.over_thumb {
            return mouse::Interaction::Idle;
        }
        layout
            .children()
            .next()
            .map_or_else(Default::default, |inner| {
                self.content.as_widget().mouse_interaction(
                    &tree.children[0],
                    inner,
                    cursor,
                    viewport,
                    renderer,
                )
            })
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
        let Some(inner) = layout.children().next() else {
            return;
        };
        let state = tree.state.downcast_ref::<State>();
        let on_thumb = state.held.is_some() || state.over_thumb;
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            inner,
            if on_thumb { cursor.levitate() } else { cursor },
            viewport,
        );

        let Some((thumb, _)) = state.page.and_then(|page| page.thumb(self.covered)) else {
            return;
        };
        if state.shown <= 0.0 {
            return;
        }
        let colour = if on_thumb { self.lit } else { self.rest };
        renderer.with_layer(layout.bounds(), |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds: thumb,
                    border: iced::border::rounded(WIDTH / 2.0),
                    ..Quad::default()
                },
                colour.scale_alpha(state.shown),
            );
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next()?,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Point, Size};

    fn page(reach: f32, offset: f32) -> Page {
        Page {
            bounds: Rectangle::new(Point::new(300.0, 60.0), Size::new(1200.0, 900.0)),
            reach,
            offset,
        }
    }

    #[test]
    fn thumb_keeps_clear_of_the_corners_and_the_player() {
        let (top, run) = page(3000.0, 0.0).thumb(90.0).unwrap();
        assert_eq!(top.y, 68.0);
        assert_eq!(top.x + top.width, 1500.0 - 4.0);
        let (bottom, _) = page(3000.0, 3000.0).thumb(90.0).unwrap();
        assert_eq!(bottom.y, top.y + run);
        assert!((bottom.y + bottom.height - (960.0 - 90.0 - 8.0)).abs() < 0.01);
    }

    #[test]
    fn thumb_stays_large_enough_to_grab() {
        let (thumb, _) = page(900_000.0, 0.0).thumb(90.0).unwrap();
        assert_eq!(thumb.height, SHORTEST);
    }

    #[test]
    fn no_thumb_when_the_page_fits() {
        assert!(page(0.0, 0.0).thumb(90.0).is_none());
        assert!(page(2.0, 0.0).thumb(90.0).is_none());
    }

    #[test]
    fn every_page_has_its_own_place() {
        let mut places = Places::default();
        places.leave_at(900.0);
        places.page = 1;
        assert_eq!(places.left_at(), 0.0);
        places.leave_at(40.0);
        places.page = 0;
        assert_eq!(places.left_at(), 900.0);

        places.keep(|page| page == 0);
        places.page = 1;
        assert_eq!(places.left_at(), 0.0);
    }
}

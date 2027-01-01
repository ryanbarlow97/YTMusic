//! A list of rows of one height that the keyboard goes through, once it was clicked or reached with Tab.
//!
//! Like in Electron, a ring shows that it has the keyboard, but not to someone who only uses the mouse.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::operation::{Focusable, Outcome};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, touch, window,
};

use std::any::Any;

/// Rows that a page is.
const PAGE: isize = 8;
const RING: f32 = 2.0;

/// What happens to a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// The keyboard is at it from now on, and picks all up to it if it is a `range`.
    Go {
        range: bool,
    },
    Play,
    Remove,
    /// It changes places with the one there.
    Move {
        to: usize,
    },
    /// Of the whole list.
    All,
    /// The pointer has pressed it.
    Point,
}

/// Where the ring goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ring {
    /// Around the list, `gap` away from it.
    List { gap: f32, radius: f32 },
    /// Inside of the row that the keyboard is at, on `surface`.
    Row { surface: Color, radius: f32 },
}

pub struct Keys<'a, Message> {
    pub count: usize,
    pub height: f32,
    /// What is above the first row.
    pub head: f32,
    /// How much of what scrolls lies under something, above and below.
    pub covered: (f32, f32),
    pub ring: Ring,
    pub color: Color,
    /// Whether nothing is in front of it that takes the keys.
    pub is_open: bool,
    /// The row that the keyboard is at.
    pub at: Box<dyn Fn() -> Option<usize> + 'a>,
    /// Nothing for what cannot be done with this list.
    pub press: Box<dyn Fn(Press, usize) -> Vec<Message> + 'a>,
    pub scroll: Box<dyn Fn(f32) -> Message + 'a>,
}

pub fn key_list<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    keys: Keys<'a, Message>,
) -> Element<'a, Message> {
    Element::new(KeyList {
        content: content.into(),
        keys,
    })
}

struct KeyList<'a, Message> {
    content: Element<'a, Message>,
    keys: Keys<'a, Message>,
}

#[derive(Debug, Default)]
pub(super) struct State {
    pub(super) has_keys: bool,
    pub(super) shows_ring: bool,
    is_edge: bool,
    is_seen: bool,
    /// How far to go once it is drawn, for a list that the keyboard has just come to.
    wish: Option<isize>,
}

impl State {
    /// For something else that Tab leads to, after all lists.
    pub(super) fn of_edge() -> Self {
        Self {
            is_edge: true,
            ..Self::default()
        }
    }
}

impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.has_keys
    }

    fn focus(&mut self) {
        self.has_keys = true;
        self.shows_ring = true;
    }

    fn unfocus(&mut self) {
        self.has_keys = false;
        self.shows_ring = false;
        self.wish = None;
    }
}

/// How far a key goes.
#[must_use]
pub fn step(key: &Key) -> Option<isize> {
    match key {
        Key::Named(Named::ArrowDown) => Some(1),
        Key::Named(Named::ArrowUp) => Some(-1),
        Key::Named(Named::PageDown) => Some(PAGE),
        Key::Named(Named::PageUp) => Some(-PAGE),
        _ => None,
    }
}

/// How far to scroll so that a row is between what covers the list.
fn way_to(top: f32, height: f32, room: f32, (above, below): (f32, f32)) -> f32 {
    let end = room - below;
    if top < above {
        top - above
    } else if top + height > end {
        top + height - end
    } else {
        0.0
    }
}

impl<Message> KeyList<'_, Message> {
    fn top(&self, place: usize) -> f32 {
        self.keys.head + place as f32 * self.keys.height
    }

    fn last(&self) -> usize {
        self.keys.count.saturating_sub(1)
    }

    /// The first row that can be seen, for a keyboard that is at none yet.
    fn start(&self, bounds: Rectangle, viewport: &Rectangle) -> usize {
        let hidden = viewport.y + self.keys.covered.0 - bounds.y - self.keys.head;
        let row = (hidden / self.keys.height).ceil().max(0.0) as usize;
        row.min(self.last())
    }

    fn go(
        &self,
        by: isize,
        range: bool,
        bounds: Rectangle,
        viewport: &Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let to = match (self.keys.at)() {
            Some(at) => at.saturating_add_signed(by).min(self.last()),
            None => self.start(bounds, viewport),
        };
        self.press(Press::Go { range }, to, shell);
        self.reveal(to, bounds, viewport, shell);
    }

    fn press(&self, press: Press, place: usize, shell: &mut Shell<'_, Message>) -> bool {
        let messages = (self.keys.press)(press, place);
        let is_done = !messages.is_empty();
        for message in messages {
            shell.publish(message);
        }
        is_done
    }

    fn reveal(
        &self,
        place: usize,
        bounds: Rectangle,
        viewport: &Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let top = bounds.y + self.top(place) - viewport.y;
        let height = self.keys.height;
        let way = way_to(top, height, viewport.height, self.keys.covered);
        if way != 0.0 {
            shell.publish((self.keys.scroll)(way));
        }
    }

    /// Whether the key was one for the list.
    fn handle(
        &self,
        key: &Key,
        held: Modifiers,
        bounds: Rectangle,
        viewport: &Rectangle,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        let at = (self.keys.at)();
        if let Some(by) = step(key) {
            if held.alt() && !held.command() && !held.logo() && by.abs() == 1 {
                let to = at.and_then(|at| at.checked_add_signed(by));
                let Some((at, to)) = at.zip(to).filter(|(_, to)| *to < self.keys.count) else {
                    return false;
                };
                let is_done = self.press(Press::Move { to }, at, shell);
                if is_done {
                    self.reveal(to, bounds, viewport, shell);
                }
                return is_done;
            }
            if held.alt() || held.command() || held.logo() {
                return false;
            }
            self.go(by, held.shift(), bounds, viewport, shell);
            return true;
        }
        match key.as_ref() {
            Key::Named(Named::Enter) if held.is_empty() => {
                at.is_some_and(|at| self.press(Press::Play, at, shell))
            }
            Key::Named(Named::Delete) if held.is_empty() => {
                at.is_some_and(|at| self.press(Press::Remove, at, shell))
            }
            Key::Character("a" | "A") if held == Modifiers::COMMAND => {
                self.press(Press::All, 0, shell)
            }
            _ => false,
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for KeyList<'_, Message> {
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
        if self.keys.count > 0 {
            let state = tree.state.downcast_mut::<State>();
            operation.focusable(None, layout.bounds(), state);
            operation.custom(None, layout.bounds(), state);
        }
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
        let bounds = layout.bounds();
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left | mouse::Button::Right
            )) | Event::Touch(touch::Event::FingerPressed { .. })
        );
        if pressed {
            let state = tree.state.downcast_mut::<State>();
            let on = bounds
                .intersection(viewport)
                .and_then(|seen| cursor.position_over(seen));
            if on.is_some() != state.has_keys {
                state.unfocus();
                state.has_keys = on.is_some();
                shell.request_redraw();
            }
            let row = on.map(|on| (on.y - bounds.y - self.keys.head) / self.keys.height);
            if let Some(row) = row.filter(|row| (0.0..self.keys.count as f32).contains(row)) {
                self.press(Press::Point, row as usize, shell);
            }
        }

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

        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                state.is_seen = bounds.intersects(viewport);
                let Some(by) = state.wish.take().filter(|_| self.keys.count > 0) else {
                    return;
                };
                match (self.keys.ring, (self.keys.at)()) {
                    // The ring is all there is to see until a row is picked
                    (Ring::List { .. }, at) if by == 0 => {
                        let to = at.unwrap_or_else(|| self.start(bounds, viewport));
                        self.reveal(to, bounds, viewport, shell);
                    }
                    _ => self.go(by, false, bounds, viewport, shell),
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if state.has_keys
                    && self.keys.is_open
                    && self.keys.count > 0
                    && !shell.is_event_captured() =>
            {
                if self.handle(key, *modifiers, bounds, viewport, shell) {
                    state.shows_ring = true;
                    shell.capture_event();
                    shell.request_redraw();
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
        let bounds = layout.bounds();
        let ring = (state.shows_ring && self.keys.is_open && self.keys.count > 0)
            .then_some(self.keys.ring)
            .and_then(|ring| match ring {
                Ring::List { gap, radius } => {
                    let out = gap + RING;
                    Some((bounds.expand(out), radius + out, None))
                }
                Ring::Row { surface, radius } => {
                    let row = Rectangle {
                        y: bounds.y + self.top((self.keys.at)()?),
                        height: self.keys.height,
                        ..bounds
                    };
                    Some((row, radius, Some(surface)))
                }
            });
        let quad = |bounds, radius, width| Quad {
            bounds,
            border: iced::border::rounded(radius)
                .width(width)
                .color(self.keys.color),
            ..Quad::default()
        };
        if let Some((row, radius, Some(surface))) = ring {
            renderer.fill_quad(quad(row, radius, 0.0), surface);
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        if let Some((around, radius, _)) = ring {
            renderer.with_layer(*viewport, |renderer| {
                renderer.fill_quad(quad(around, radius, RING), Color::TRANSPARENT);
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

/// Which list the keyboard goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum To {
    Next,
    Previous,
    /// One that can be seen, and this far into it.
    Seen(isize),
}

/// Takes the keyboard from what has it to a list, and says `then` if there is one.
pub fn to_list<T: Clone + Send + 'static>(to: To, then: T) -> impl Operation<T> {
    Look {
        to,
        then,
        lists: Vec::new(),
    }
}

struct Look<T> {
    to: To,
    then: T,
    /// Whether each has the keyboard, and whether it can be seen.
    lists: Vec<(bool, bool)>,
}

fn choose(to: To, lists: &[(bool, bool)]) -> Option<usize> {
    let count = lists.len();
    let now = lists.iter().position(|(has_keys, _)| *has_keys);
    let seen = || lists.iter().position(|(_, is_seen)| *is_seen);
    let last_seen = || lists.iter().rposition(|(_, is_seen)| *is_seen);
    if count == 0 {
        return None;
    }
    Some(match (to, now) {
        (To::Next, Some(now)) => (now + 1) % count,
        (To::Previous, Some(now)) => (now + count - 1) % count,
        (To::Previous, None) => last_seen().unwrap_or(count - 1),
        (To::Next | To::Seen(_), _) => seen().unwrap_or(0),
    })
}

impl<T: Clone + Send + 'static> Operation<T> for Look<T> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Any) {
        let list = state.downcast_ref::<State>();
        // The arrows only go to lists
        let is_meant = |list: &&State| !list.is_edge || !matches!(self.to, To::Seen(_));
        if let Some(list) = list.filter(is_meant) {
            self.lists.push((list.has_keys, list.is_seen));
        }
    }

    fn finish(&self) -> Outcome<T> {
        let Some(chosen) = choose(self.to, &self.lists) else {
            return Outcome::None;
        };
        let by = match self.to {
            To::Seen(by) => by,
            To::Next | To::Previous => 0,
        };
        Outcome::Chain(Box::new(Give {
            chosen,
            by,
            then: self.then.clone(),
            place: 0,
        }))
    }
}

struct Give<T> {
    chosen: usize,
    by: isize,
    then: T,
    place: usize,
}

impl<T: Clone + Send> Operation<T> for Give<T> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        state.unfocus();
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Any) {
        if let Some(list) = state.downcast_mut::<State>() {
            if self.place == self.chosen {
                list.focus();
                list.wish = Some(self.by);
            }
            self.place += 1;
        }
    }

    fn finish(&self) -> Outcome<T> {
        Outcome::Some(self.then.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_brought_out_from_under_what_covers_it() {
        let way = |top| way_to(top, 56.0, 900.0, (72.0, 116.0));
        assert_eq!(way(72.0), 0.0);
        assert_eq!(way(728.0), 0.0);
        assert_eq!(way(16.0), -56.0);
        assert_eq!(way(-500.0), -572.0);
        assert_eq!(way(784.0), 56.0);
    }

    #[test]
    fn tab_goes_around_and_the_arrows_stay_on_the_screen() {
        let seen = [(false, false), (false, true), (false, true)];
        assert_eq!(choose(To::Seen(1), &seen), Some(1));
        assert_eq!(choose(To::Next, &seen), Some(1));
        assert_eq!(choose(To::Previous, &seen), Some(2));
        let last = [(false, true), (false, true), (true, true)];
        assert_eq!(choose(To::Next, &last), Some(0));
        assert_eq!(choose(To::Previous, &last), Some(1));
        assert_eq!(choose(To::Next, &[]), None);
        assert_eq!(choose(To::Seen(1), &[(false, false)]), Some(0));
    }
}

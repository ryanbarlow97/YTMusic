//! Names of which some lead to a page, on as many lines as they may have, as in Electron's `Links.vue`.

use std::borrow::Cow;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self, Paragraph as _, Renderer as _, Span};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell};
use iced::{Color, Element, Event, Font, Length, Rectangle, Size, Theme, Vector, mouse};
use ytmusic_core::{BrowseTarget, Item, ItemKind, Link, Track};

use crate::state::UiMessage;
use crate::widgets::ahead::{Hints, Rest};
use crate::widgets::clip_text::Shape;

const UNDERLINE: (f32, f32) = (3.0, 1.0);

pub struct Links<'a, M> {
    parts: Vec<Part<'a, M>>,
    shape: Shape,
    underline: (f32, f32),
    color: Color,
    lit: Color,
}

struct Part<'a, M> {
    text: Cow<'a, str>,
    open: Option<M>,
}

/// `color` is that of all of it, and `lit` that of a link that the pointer is on.
pub fn links<'a, M>(color: Color, lit: Color) -> Links<'a, M> {
    Links {
        parts: Vec::new(),
        shape: Shape::ONE_LINE,
        underline: UNDERLINE,
        color,
        lit,
    }
}

impl<'a, M> Links<'a, M> {
    #[must_use]
    pub fn text(mut self, text: impl Into<Cow<'a, str>>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.parts.push(Part { text, open: None });
        }
        self
    }

    #[must_use]
    pub fn link(mut self, text: impl Into<Cow<'a, str>>, open: Option<M>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.parts.push(Part { text, open });
        }
        self
    }

    /// With commas between them.
    #[must_use]
    pub fn names(
        mut self,
        names: impl IntoIterator<Item = &'a Link>,
        open: impl Fn(&BrowseTarget) -> M,
    ) -> Self {
        let names = names.into_iter();
        let said = names.filter(|name| !name.text.trim().is_empty());
        for (place, name) in said.enumerate() {
            if place > 0 {
                self = self.text(", ");
            }
            self = self.link(name.text.trim(), name.browse.as_ref().map(&open));
        }
        self
    }

    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.shape.size = size;
        self
    }

    #[must_use]
    pub const fn line_height(mut self, line_height: f32) -> Self {
        self.shape.line_height = line_height;
        self
    }

    #[must_use]
    pub const fn font(mut self, font: Font) -> Self {
        self.shape.font = Some(font);
        self
    }

    #[must_use]
    pub const fn lines(mut self, lines: u8) -> Self {
        self.shape.lines = lines;
        self
    }

    #[must_use]
    pub const fn centred(mut self) -> Self {
        self.shape.align = text::Alignment::Center;
        self
    }

    /// How far below the letters the line under a link goes, and how thick it is.
    #[must_use]
    pub const fn underlined(mut self, below: f32, thick: f32) -> Self {
        self.underline = (below, thick);
        self
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// What fits, and how many of the parts are in that.
    fn paragraph(&self, width: f32, font: Font, over: Option<usize>) -> (Paragraph, usize) {
        self.shape.clip(&self.to_string(), width, |shown, is_cut| {
            let mut spans: Vec<Span<'_, ()>> = Vec::with_capacity(self.parts.len() + 1);
            let mut from = 0;
            for (place, part) in self.parts.iter().enumerate() {
                let to = (from + part.text.len()).min(shown.len());
                if from == to {
                    break;
                }
                let color = (over == Some(place)).then_some(self.lit);
                spans.push(Span::new(&shown[from..to]).color_maybe(color));
                from = to;
            }
            let count = spans.len();
            if is_cut {
                spans.push(Span::new("…"));
            }
            (self.shape.of_spans(&spans, width, font), count)
        })
    }

    /// The link at a place of the text.
    fn link_at(&self, state: &State, at: iced::Point) -> Option<usize> {
        let mut lines = state.paragraph.buffer().layout_runs();
        let is_on = |from: f32, long: f32, at: f32| (from..from + long).contains(&at);
        let line = lines.find(|line| is_on(line.line_top, line.line_height, at.y))?;
        let mut letters = line.glyphs.iter();
        let part = letters
            .find(|letter| is_on(letter.x, letter.w, at.x))?
            .metadata;
        let is_link = part < state.shown && self.parts.get(part)?.open.is_some();
        is_link.then_some(part)
    }
}

/// What a paragraph was made of.
#[derive(Debug, Clone, PartialEq)]
struct Made {
    shape: Shape,
    width: f32,
    font: Font,
    lit: Color,
    over: Option<usize>,
}

#[derive(Default)]
struct State {
    paragraph: Paragraph,
    shown: usize,
    texts: Vec<String>,
    made: Option<Made>,
    /// The link that the pointer is on, and the one that it has pressed.
    over: Option<usize>,
    pressed: Option<usize>,
    rest: Rest,
}

impl State {
    fn make<M>(&mut self, links: &Links<'_, M>, width: f32, font: Font) {
        let made = Made {
            shape: links.shape,
            width,
            font,
            lit: links.lit,
            over: self.over,
        };
        let texts = links.parts.iter().map(|part| part.text.as_ref());
        let same = texts.clone().eq(self.texts.iter().map(String::as_str));
        if same && self.made.as_ref() == Some(&made) {
            return;
        }
        if !same {
            self.texts = texts.map(str::to_owned).collect();
        }
        (self.paragraph, self.shown) = links.paragraph(width, font, self.over);
        self.made = Some(made);
    }
}

impl<M: Clone + Hints> Widget<M, Theme, iced::Renderer> for Links<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        state.make(self, limits.max().width, renderer.default_font());
        layout::Node::new(limits.resolve(
            Length::Shrink,
            Length::Shrink,
            state.paragraph.min_bounds(),
        ))
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.to_string());
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let at = bounds
            .intersection(viewport)
            .and_then(|seen| cursor.position_over(seen));
        let over = at.and_then(|at| self.link_at(state, at - Vector::new(bounds.x, bounds.y)));
        if over != state.over {
            state.over = over;
            state.rest = Rest::default();
            if let Some(Made { width, font, .. }) = state.made {
                state.make(self, width, font);
            }
            shell.request_redraw();
        }
        let open = over.and_then(|over| self.parts[over].open.as_ref());
        if let Some(hint) = open.and_then(Hints::hint)
            && state.rest.is_due(true, event, shell)
        {
            shell.publish(hint);
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over.is_some() => {
                state.pressed = over;
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let Some(pressed) = state.pressed.take() else {
                    return;
                };
                if over == Some(pressed)
                    && let Some(open) = open
                {
                    shell.publish(open.clone());
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        match tree.state.downcast_ref::<State>().over {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::None,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        widget::text::draw(
            renderer,
            style,
            bounds,
            &state.paragraph,
            widget::text::Style {
                color: Some(self.color),
            },
            viewport,
        );
        let Some(over) = state.over.filter(|_| bounds.intersects(viewport)) else {
            return;
        };
        let (below, thick) = self.underline;
        for line in state.paragraph.buffer().layout_runs() {
            let letters = line.glyphs.iter().filter(|letter| letter.metadata == over);
            let ends = letters.map(|letter| (letter.x, letter.x + letter.w));
            let ends = ends.reduce(|(from, to), (x, end)| (from.min(x), to.max(end)));
            if let Some((from, to)) = ends {
                let line = Rectangle {
                    x: bounds.x + from,
                    y: (bounds.y + line.line_y + below).round(),
                    width: to - from,
                    height: thick,
                };
                renderer.fill_quad(
                    Quad {
                        bounds: line,
                        ..Quad::default()
                    },
                    self.lit,
                );
            }
        }
    }
}

impl<'a, M: Clone + Hints + 'a> From<Links<'a, M>> for Element<'a, M, Theme, iced::Renderer> {
    fn from(links: Links<'a, M>) -> Self {
        Element::new(links)
    }
}

impl<M> std::fmt::Display for Links<'_, M> {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.parts
            .iter()
            .try_for_each(|part| to.write_str(&part.text))
    }
}

/// What is under the title of something in a list: the artists, or else what there is to say about it.
pub fn said_below(item: &Item) -> impl Iterator<Item = &Link> {
    let year = item.year();
    let details = item.details.iter();
    let details = details.filter(move |link| Some(link.text.trim()) != year);
    let has_artists = !item.artists.is_empty();
    let artists = item.artists.iter();
    artists.chain(details.filter(move |_| !has_artists))
}

/// Who plays a song. Sometimes only the channel is known.
pub fn players(track: &Track, color: Color) -> Links<'_, UiMessage> {
    let channel = track.channel_id.as_deref().map(str::trim);
    let channel = channel.filter(|id| !id.is_empty()).map(|id| BrowseTarget {
        id: id.to_owned(),
        params: None,
        kind: Some(ItemKind::Artist),
    });
    let mut said = links(color, color);
    let names = track.artists.iter().map(|artist| artist.text.trim());
    if names.clone().all(str::is_empty) {
        return said.link(track.author.trim(), channel.map(UiMessage::OpenBrowse));
    }
    for (artist, name) in track.artists.iter().zip(names) {
        if name.is_empty() {
            continue;
        }
        let is_first = said.is_empty();
        let target = artist.browse.clone();
        let target = target.or_else(|| channel.clone().filter(|_| is_first));
        if !is_first {
            said = said.text(", ");
        }
        said = said.link(name, target.map(UiMessage::OpenBrowse));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::FONT_SEMIBOLD;

    fn names(names: &[&str]) -> Vec<Link> {
        let link = |name: &&str| Link {
            text: (*name).to_owned(),
            browse: Some(BrowseTarget {
                id: format!("UC{name}"),
                params: None,
                kind: None,
            }),
        };
        names.iter().map(link).collect()
    }

    fn shown(names: &[Link], width: f32, lines: u8) -> (Links<'_, String>, State) {
        let made = links(Color::BLACK, Color::WHITE)
            .names(names, |target| target.id.clone())
            .size(13.0)
            .line_height(1.38)
            .lines(lines);
        let mut state = State::default();
        state.make(&made, width, FONT_SEMIBOLD);
        (made, state)
    }

    #[test]
    fn every_name_is_a_link_of_its_own() {
        let names = names(&["Katy Perry", "", "Rihanna"]);
        let (made, state) = shown(&names, 400.0, 1);
        let size = state.paragraph.min_bounds();
        let at = |x: f32| {
            let part = made.link_at(&state, iced::Point::new(x, size.height / 2.0))?;
            made.parts[part].open.clone()
        };
        assert_eq!(at(4.0).as_deref(), Some("UCKaty Perry"));
        assert_eq!(at(size.width - 4.0).as_deref(), Some("UCRihanna"));
        assert_eq!(made.parts.len(), 3);
    }

    #[test]
    fn what_is_cut_off_is_no_link() {
        let names = names(&["Então é Natal", "Justin Timberlake", "P!nk", "Rihanna"]);
        for width in [2.0, 30.0, 96.0, 104.0, 120.0, 300.0] {
            for lines in 1..=2 {
                let (made, state) = shown(&names, width, lines);
                let size = state.paragraph.min_bounds();
                assert!(size.width <= width, "{size:?} in {width}");
                assert!(size.height <= f32::from(lines) * 13.0 * 1.38 + 1.0);
                assert!(state.shown <= made.parts.len());
            }
        }
    }
}

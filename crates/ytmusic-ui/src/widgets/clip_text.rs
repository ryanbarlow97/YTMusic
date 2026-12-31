//! Text that ends in an ellipsis where its space does, like Electron's `.clip` and `line-clamp`.

use std::borrow::Cow;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::alignment::Vertical;
use iced::{Color, Element, Font, Length, Pixels, Rectangle, Size, Theme, mouse};

pub struct ClipText<'a> {
    content: Cow<'a, str>,
    shape: Shape,
    color: Option<Color>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub(super) size: f32,
    pub(super) line_height: f32,
    pub(super) font: Option<Font>,
    pub(super) lines: u8,
    pub(super) align: text::Alignment,
}

/// On one line, unless told otherwise. Text without a colour takes on that of what it is in.
pub fn clip_text<'a>(content: impl Into<Cow<'a, str>>) -> ClipText<'a> {
    ClipText {
        content: content.into(),
        shape: Shape::ONE_LINE,
        color: None,
    }
}

impl ClipText<'_> {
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

    #[must_use]
    pub const fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
}

impl Shape {
    pub(super) const ONE_LINE: Self = Self {
        size: 14.0,
        line_height: 1.4,
        font: None,
        lines: 1,
        align: text::Alignment::Default,
    };

    fn text<C>(self, content: C, width: f32, default: Font) -> text::Text<C, Font> {
        let one = self.lines == 1;
        text::Text {
            content,
            bounds: Size::new(if one { f32::INFINITY } else { width }, f32::INFINITY),
            size: Pixels(self.size),
            line_height: text::LineHeight::Relative(self.line_height),
            font: self.font.unwrap_or(default),
            align_x: self.align,
            align_y: Vertical::Top,
            shaping: text::Shaping::Auto,
            wrapping: if one {
                text::Wrapping::None
            } else {
                text::Wrapping::WordOrGlyph
            },
        }
    }

    pub(super) fn of_spans(
        self,
        spans: &[text::Span<'_, ()>],
        width: f32,
        default: Font,
    ) -> Paragraph {
        Paragraph::with_spans(self.text(spans, width, default))
    }

    fn fits(self, paragraph: &Paragraph, width: f32) -> bool {
        let size = paragraph.min_bounds();
        let height = f32::from(self.lines) * self.size * self.line_height;
        size.width <= width && size.height <= height + 1.0
    }

    /// As much of `content` as fits. `make` gets that, and whether an ellipsis belongs after it.
    pub(super) fn clip<T>(
        self,
        content: &str,
        width: f32,
        make: impl Fn(&str, bool) -> (Paragraph, T),
    ) -> (Paragraph, T) {
        let whole = make(content, false);
        if self.fits(&whole.0, width) {
            return whole;
        }
        let ends: Vec<usize> = content.char_indices().map(|(at, _)| at).collect();
        let part = |count: usize| make(content[..ends[count]].trim_end(), true);
        let counts: Vec<usize> = (0..ends.len()).collect();
        match counts.partition_point(|count| self.fits(&part(*count).0, width)) {
            0 => make("", false),
            fitting => part(fitting - 1),
        }
    }
}

impl ClipText<'_> {
    fn paragraph(&self, width: f32, default: Font) -> Paragraph {
        let shape = self.shape;
        let made = shape.clip(&self.content, width, |shown, is_cut| {
            let shown = if is_cut {
                Cow::Owned(format!("{shown}…"))
            } else {
                Cow::Borrowed(shown)
            };
            let text = shape.text(shown.as_ref(), width, default);
            (Paragraph::with_text(text), ())
        });
        made.0
    }
}

#[derive(Default)]
struct State {
    paragraph: Paragraph,
    content: String,
    drawn: Option<(Shape, f32)>,
}

impl<M> Widget<M, Theme, iced::Renderer> for ClipText<'_> {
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
        let width = limits.max().width;
        if state.drawn != Some((self.shape, width)) || state.content != self.content {
            state.paragraph = self.paragraph(width, renderer.default_font());
            state.drawn = Some((self.shape, width));
            state.content.clear();
            state.content.push_str(&self.content);
        }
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
        operation.text(None, layout.bounds(), &self.content);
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
        widget::text::draw(
            renderer,
            style,
            layout.bounds(),
            &tree.state.downcast_ref::<State>().paragraph,
            widget::text::Style { color: self.color },
            viewport,
        );
    }
}

impl<'a, M: 'a> From<ClipText<'a>> for Element<'a, M, Theme, iced::Renderer> {
    fn from(text: ClipText<'a>) -> Self {
        Element::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::FONT_SEMIBOLD;

    const NAMES: &str = "Justin Timberlake, Katy Perry, Rihanna, Então é Natal, P!nk and many more";

    fn clip(lines: u8, width: f32) -> (Size, f32) {
        let text = clip_text(NAMES).size(13.0).line_height(1.38).lines(lines);
        let clipped = text.paragraph(width, FONT_SEMIBOLD);
        (clipped.min_bounds(), 13.0 * 1.38)
    }

    #[test]
    fn text_stays_inside_its_space() {
        for width in [20.0, 84.0, 150.0, 400.0] {
            for lines in 1..=3 {
                let (size, line) = clip(lines, width);
                assert!(size.width <= width, "{size:?} in {width}");
                assert!(size.height <= f32::from(lines) * line + 1.0, "{size:?}");
            }
        }
    }

    #[test]
    fn text_uses_the_lines_it_may_have() {
        let (size, line) = clip(2, 150.0);
        assert!(size.height > 1.5 * line);
        let (size, line) = clip(2, 1000.0);
        assert!(size.height < 1.5 * line);
    }

    #[test]
    fn nothing_is_shown_without_room_for_an_ellipsis() {
        assert_eq!(clip(1, 2.0).0.width, 0.0);
    }
}

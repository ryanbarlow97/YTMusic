//! Text on one line that ends in an ellipsis where its space does.

use std::borrow::Cow;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::alignment::Vertical;
use iced::{Color, Element, Font, Length, Pixels, Rectangle, Size, Theme, mouse};

use crate::widgets::fit_title::{shortened, text_width};

pub struct OneLine<'a> {
    content: Cow<'a, str>,
    size: f32,
    line_height: f32,
    font: Option<Font>,
    color: Option<Color>,
}

/// Electron's `.clip`. Text without a colour takes on that of what it is in.
pub fn one_line<'a>(content: impl Into<Cow<'a, str>>) -> OneLine<'a> {
    OneLine {
        content: content.into(),
        size: 14.0,
        line_height: 1.4,
        font: None,
        color: None,
    }
}

impl OneLine<'_> {
    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    #[must_use]
    pub const fn line_height(mut self, line_height: f32) -> Self {
        self.line_height = line_height;
        self
    }

    #[must_use]
    pub const fn font(mut self, font: Font) -> Self {
        self.font = Some(font);
        self
    }

    #[must_use]
    pub const fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
}

#[derive(Default)]
struct State {
    paragraph: Paragraph,
    content: String,
    shape: Option<(f32, f32, f32, Font)>,
}

impl<M> Widget<M, Theme, iced::Renderer> for OneLine<'_> {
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
        let font = self.font.unwrap_or_else(|| renderer.default_font());
        let width = limits.max().width;
        let shape = Some((width, self.size, self.line_height, font));
        if state.shape != shape || state.content != self.content {
            let mut shown = shortened(&self.content, self.size, font, width);
            if shown == "…" && text_width(&shown, self.size, font) > width {
                shown = "".into();
            }
            state.paragraph = Paragraph::with_text(text::Text {
                content: &shown,
                bounds: Size::INFINITE,
                size: Pixels(self.size),
                line_height: text::LineHeight::Relative(self.line_height),
                font,
                align_x: text::Alignment::Default,
                align_y: Vertical::Top,
                shaping: text::Shaping::Auto,
                wrapping: text::Wrapping::None,
            });
            state.shape = shape;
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

impl<'a, M: 'a> From<OneLine<'a>> for Element<'a, M, Theme, iced::Renderer> {
    fn from(line: OneLine<'a>) -> Self {
        Element::new(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::FONT_SEMIBOLD;

    #[test]
    fn names_stay_inside_their_space() {
        let name = "Love Story (Taylor’s Version)";
        for width in [20.0, 84.0, 150.0, 400.0] {
            let shown = shortened(name, 15.0, FONT_SEMIBOLD, width);
            assert!(text_width(&shown, 15.0, FONT_SEMIBOLD) <= width);
            assert_eq!(shown.ends_with('…'), width < 300.0, "{shown} in {width}");
        }
    }
}

//! The four lyric lines on the card in the Playing tab, as in Electron's `NowPlaying.vue`.

use iced::advanced::Widget;
use iced::advanced::graphics::text::Paragraph;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{Tree, tree};
use iced::alignment::Vertical;
use iced::{Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, mouse};

use super::fade::strips;
use crate::state::PreviewLine;
use crate::theme::FONT_LABEL;

/// Always this high, so that longer lines do not push what is below up and down.
const HEIGHT: f32 = 144.0;
const GAP: f32 = 7.0;
const SIZE: f32 = 18.0;
const LINE_HEIGHT: f32 = 1.22;

/// `rest` is the colour of the lines that are not being sung.
pub fn lyrics_preview<'a, Message: 'a>(
    lines: Vec<PreviewLine>,
    now: Color,
    rest: Color,
) -> Element<'a, Message> {
    Element::new(LyricsPreview { lines, now, rest })
}

struct LyricsPreview {
    lines: Vec<PreviewLine>,
    now: Color,
    rest: Color,
}

#[derive(Default)]
struct State {
    width: f32,
    lines: Vec<(String, Paragraph)>,
}

impl<Message> Widget<Message, Theme, Renderer> for LyricsPreview {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(HEIGHT))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let width = limits.max().width;
        let texts = || self.lines.iter().map(|line| line.text.as_str());
        if state.width != width || !state.lines.iter().map(|(text, _)| text).eq(texts()) {
            state.width = width;
            state.lines = texts()
                .map(|content| {
                    let paragraph = Paragraph::with_text(text::Text {
                        content,
                        bounds: Size::new(width, f32::INFINITY),
                        size: Pixels(SIZE),
                        line_height: text::LineHeight::Relative(LINE_HEIGHT),
                        font: FONT_LABEL,
                        align_x: text::Alignment::Default,
                        align_y: Vertical::Top,
                        shaping: text::Shaping::Auto,
                        wrapping: text::Wrapping::WordOrGlyph,
                    });
                    (content.to_owned(), paragraph)
                })
                .collect();
        }
        layout::Node::new(Size::new(width, HEIGHT))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let mut y = bounds.y;
        for (line, (_, paragraph)) in self
            .lines
            .iter()
            .zip(&tree.state.downcast_ref::<State>().lines)
        {
            let text = Rectangle::new(Point::new(bounds.x, y), paragraph.min_bounds());
            let color = if line.is_now { self.now } else { self.rest };
            for (strip, strength) in strips(text, bounds, |share| (1.0 - share) / 0.24) {
                if let Some(clip) = strip.intersection(viewport) {
                    renderer.fill_paragraph(
                        paragraph,
                        text.position(),
                        color.scale_alpha(strength),
                        clip,
                    );
                }
            }
            y += text.height + GAP;
        }
    }
}

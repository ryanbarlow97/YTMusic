//! Something that comes in from the right as it fades in, and goes the same way, as the queue does over
//! the full screen player in Electron (`drawer-enter-active` in `Stage.vue`).

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse};

use super::timing::{EASE, OUT, timed};
use super::veil::{keep, lay};

const FADES: f32 = 0.2;
const MOVES: f32 = 0.28;
const WAY: f32 = 24.0;

/// Whether something is there, and how far it has come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slide {
    is_wanted: bool,
    /// How much of it was there and how far away it was when that changed.
    from: (f32, f32),
    secs: f32,
}

impl Default for Slide {
    fn default() -> Self {
        Self {
            is_wanted: false,
            from: (0.0, WAY),
            secs: MOVES,
        }
    }
}

impl Slide {
    pub fn want(&mut self, is_wanted: bool) {
        if self.is_wanted != is_wanted {
            *self = Self {
                is_wanted,
                from: self.now(),
                secs: 0.0,
            };
        }
    }

    pub fn step(&mut self, secs: f32) {
        self.secs = (self.secs + secs).min(MOVES);
    }

    pub const fn is_wanted(self) -> bool {
        self.is_wanted
    }

    /// It is still there while it goes.
    pub fn is_there(self) -> bool {
        self.is_wanted || self.secs < MOVES
    }

    /// How much of it is there, and how far to the right.
    fn now(self) -> (f32, f32) {
        let (there, away) = if self.is_wanted {
            (1.0, 0.0)
        } else {
            (0.0, WAY)
        };
        let mix = |from: f32, to: f32, along: f32| from + (to - from) * along;
        (
            mix(self.from.0, there, timed(EASE, self.secs / FADES)),
            mix(self.from.1, away, timed(OUT, self.secs / MOVES)),
        )
    }
}

pub fn sliding<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    slide: Slide,
) -> Element<'a, Message> {
    Element::new(Sliding {
        content: content.into(),
        slide,
    })
}

struct Sliding<'a, Message> {
    content: Element<'a, Message>,
    slide: Slide,
}

impl<Message> Widget<Message, Theme, Renderer> for Sliding<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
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
        self.content.as_widget_mut().layout(tree, renderer, limits)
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
            .operate(tree, layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let (there, away) = self.slide.now();
        let draw = |renderer: &mut Renderer| {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        };
        if there >= 1.0 && away <= 0.0 {
            return draw(renderer);
        }
        keep(renderer, "slide", *viewport);
        renderer.with_layer(*viewport, |renderer| {
            renderer.with_translation(Vector::new(away, 0.0), draw);
        });
        lay(renderer, "slide", *viewport, 1.0 - there);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_goes_and_turns_round() {
        let mut slide = Slide::default();
        assert!(!slide.is_there());

        slide.want(true);
        assert_eq!(slide.now(), (0.0, WAY));
        slide.step(0.1);
        let (there, away) = slide.now();
        assert!((0.5..1.0).contains(&there) && (0.0..12.0).contains(&away));

        slide.want(false);
        assert_eq!(slide.now(), (there, away));
        assert!(slide.is_there() && !slide.is_wanted());
        slide.step(1.0);
        assert_eq!(slide.now(), (0.0, WAY));
        assert!(!slide.is_there());

        slide.want(true);
        slide.step(1.0);
        assert_eq!(slide.now(), (1.0, 0.0));
    }
}

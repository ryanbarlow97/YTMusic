//! The three bars beside the song that is playing, as in Electron's `PlayingBars.vue`.
//!
//! They keep time themselves. Were it the app's clock, every step would build the whole window anew.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget};
use iced::time::Instant;
use iced::{Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse, window};

use super::smooth_scroll::ease;

const LOWEST: f32 = 0.25;
const RESTING: [f32; 3] = [0.45, 0.85, 0.60];
/// How long each bar takes for one way, and how far it is on it at the start.
const BEATS: [(f32, f32); 3] = [(0.9, 0.2), (0.62, 0.5), (1.1, 0.8)];

/// `size` is the height. They rest unless `playing`.
pub fn playing_bars<'a, Message: 'a>(
    playing: bool,
    color: Color,
    size: f32,
) -> Element<'a, Message> {
    Element::new(PlayingBars {
        playing,
        color,
        size: Size::new((size * 13.0 / 14.0).round(), size),
    })
}

struct PlayingBars {
    playing: bool,
    color: Color,
    size: Size,
}

#[derive(Debug, Default)]
struct State {
    start: Option<Instant>,
    seconds: f32,
}

/// How high each bar is, as a share of the full height.
fn heights(seconds: f32) -> [f32; 3] {
    BEATS.map(|(beat, ahead)| {
        let way = ((seconds + ahead) / beat) % 2.0;
        let share = if way > 1.0 { 2.0 - way } else { way };
        LOWEST + (1.0 - LOWEST) * ease(0.0, share).0
    })
}

impl<Message> Widget<Message, Theme, Renderer> for PlayingBars {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.size.width.into(), self.size.height.into())
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(self.size)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && self.playing
            && layout.bounds().intersects(viewport)
        {
            let state = tree.state.downcast_mut::<State>();
            let start = *state.start.get_or_insert(*now);
            state.seconds = now.saturating_duration_since(start).as_secs_f32();
            shell.request_redraw();
        }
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
        if !bounds.intersects(viewport) {
            return;
        }
        let heights = if self.playing {
            heights(tree.state.downcast_ref::<State>().seconds)
        } else {
            RESTING
        };
        let gap = bounds.height / 7.0;
        let width = (bounds.width - 2.0 * gap) / 3.0;
        for (bar, height) in heights.into_iter().enumerate() {
            let height = bounds.height * height;
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle {
                        x: bounds.x + bar as f32 * (width + gap),
                        y: bounds.y + bounds.height - height,
                        width,
                        height,
                    },
                    snap: false,
                    ..Quad::default()
                },
                self.color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_beat_as_in_electron() {
        // The first bar is at the top after 0.7 s, at the bottom 0.9 s later and at the top again
        for (seconds, height) in [(0.7, 1.0), (1.6, 0.25), (2.5, 1.0)] {
            assert!((heights(seconds)[0] - height).abs() < 0.001);
        }
        for step in 0..400 {
            let all = heights(step as f32 * 0.05);
            assert!(all.iter().all(|height| (0.25..=1.0).contains(height)));
        }
    }
}

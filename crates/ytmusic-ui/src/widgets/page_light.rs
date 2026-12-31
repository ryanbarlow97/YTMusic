//! The light that a sleeve throws on the top of a page, as in Electron's `Ambient.vue`.
//!
//! It fades from one sleeve to the next by itself. Were it the app's clock, every step would build the
//! whole window anew.

use iced::advanced::image::{Handle, Image, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::time::Instant;
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse, window};

use super::smooth_scroll::ease;

const HEIGHT: f32 = 640.0;
const SECONDS: f32 = 1.0;

/// A `page` that opens is in its light from the start. After that, another light fades in.
pub fn page_light<'a, Message: 'a>(
    page: u64,
    light: Option<Handle>,
    opacity: f32,
) -> Element<'a, Message> {
    Element::new(PageLight {
        page,
        light,
        opacity,
    })
}

struct PageLight {
    page: u64,
    light: Option<Handle>,
    opacity: f32,
}

#[derive(Debug)]
struct State {
    page: u64,
    /// The last one is on its way in, over the others.
    layers: Vec<Layer>,
}

#[derive(Debug)]
struct Layer {
    light: Option<Handle>,
    start: Option<Instant>,
    /// From 0 to 1.
    along: f32,
}

impl Layer {
    fn new(light: Option<Handle>, along: f32) -> Self {
        Self {
            light,
            start: None,
            along,
        }
    }
}

impl State {
    fn follow(&mut self, page: u64, light: Option<&Handle>) {
        if self.page != page {
            self.page = page;
            self.layers = vec![Layer::new(light.cloned(), 1.0)];
            return;
        }
        let last = self.layers.last().and_then(|layer| layer.light.as_ref());
        if last.map(Handle::id) != light.map(Handle::id) {
            self.layers.push(Layer::new(light.cloned(), 0.0));
        }
    }

    /// Whether there is more to come.
    fn step(&mut self, now: Instant) -> bool {
        for layer in &mut self.layers {
            let start = *layer.start.get_or_insert(now);
            let seconds = now.saturating_duration_since(start).as_secs_f32();
            layer.along = layer.along.max(seconds / SECONDS).min(1.0);
        }
        // What is below one that is all there does not show
        if let Some(all_there) = self.layers.iter().rposition(|layer| layer.along >= 1.0) {
            self.layers.drain(..all_there);
        }
        self.layers.len() > 1
    }

    /// How opaque to draw each layer, from the lowest up, so that together they are never more nor less
    /// than `opacity`.
    fn opacities(&self, opacity: f32) -> Vec<f32> {
        let (mut left, mut through) = (1.0, 1.0);
        let mut found: Vec<f32> = self
            .layers
            .iter()
            .rev()
            .map(|layer| {
                let share = left * ease(0.0, layer.along).0;
                left -= share;
                if layer.light.is_none() || through <= f32::EPSILON {
                    return 0.0;
                }
                let shown = (opacity * share / through).min(1.0);
                through *= 1.0 - shown;
                shown
            })
            .collect();
        found.reverse();
        found
    }
}

impl<Message> Widget<Message, Theme, Renderer> for PageLight {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            page: self.page,
            layers: vec![Layer::new(self.light.clone(), 1.0)],
        })
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        state.follow(self.page, self.light.as_ref());
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let state = tree.state.downcast_mut::<State>();
            if state.step(*now) {
                shell.request_redraw();
            }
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
        let bounds = Rectangle {
            height: HEIGHT,
            ..layout.bounds()
        };
        if bounds.intersection(viewport).is_none() {
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        for (layer, opacity) in state.layers.iter().zip(state.opacities(self.opacity)) {
            if let Some(light) = &layer.light
                && opacity > 0.0
            {
                renderer.draw_image(Image::new(light.clone()).opacity(opacity), bounds, bounds);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn light(shade: u8) -> Handle {
        Handle::from_rgba(1, 1, vec![shade, shade, shade, 255])
    }

    #[test]
    fn page_opens_in_its_light_and_another_one_fades_in() {
        let (red, blue) = (light(10), light(20));
        let mut state = State {
            page: 1,
            layers: vec![Layer::new(Some(red.clone()), 1.0)],
        };
        let start = Instant::now();
        assert!(!state.step(start));
        assert_eq!(state.opacities(0.85), [0.85]);

        state.follow(1, Some(&blue));
        assert!(state.step(start));
        let new = state.opacities(0.85);
        assert!((new[0] - 0.85).abs() < 0.001 && new[1] < 0.001);

        assert!(state.step(start + Duration::from_millis(500)));
        let half = state.opacities(0.85);
        let below = half[0] * (1.0 - half[1]);
        assert!((below - 0.425).abs() < 0.01 && (half[1] - 0.425).abs() < 0.01);

        assert!(!state.step(start + Duration::from_secs(1)));
        assert_eq!(state.opacities(0.85), [0.85]);

        // Another page does not fade
        state.follow(2, Some(&red));
        assert_eq!(state.opacities(0.85), [0.85]);
    }

    #[test]
    fn light_can_go_out() {
        let mut state = State {
            page: 1,
            layers: vec![Layer::new(Some(light(10)), 1.0)],
        };
        let start = Instant::now();
        state.follow(1, None);
        assert!(state.step(start));
        assert!(state.step(start + Duration::from_millis(500)));
        let half = state.opacities(0.8);
        assert!((half[0] - 0.4).abs() < 0.01 && half[1] == 0.0);
        assert!(!state.step(start + Duration::from_secs(1)));
        assert_eq!(state.opacities(0.8), [0.0]);
    }
}

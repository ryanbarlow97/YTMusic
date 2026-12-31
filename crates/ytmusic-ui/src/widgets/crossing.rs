//! The way between the player bar and the full screen player, as Chrome makes it from `toggleStage` in
//! Electron: one look of the window fades over the other, and the sleeve goes from its one place to the
//! other.
//!
//! For one more frame the window stays as it was, without the sleeve, and a picture of it is kept. From
//! the next frame on it is the other one, with that picture fading away over it.

use std::cell::{Cell, RefCell};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::time::{Duration, Instant};
use iced::widget::image;
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Shadow, Size, Theme, Vector, border, mouse,
    window,
};

use super::sleeve::draw_cover;
use super::timing::{EASE, timed};
use super::veil::{can_fade, keep, lay};

const LASTS: Duration = Duration::from_millis(250);
const WINDOW: &str = "window";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    Still,
    /// The window is as it was for one more frame.
    Leaving,
    Arriving,
}

#[derive(Debug, Clone, Default)]
pub struct Crossing {
    pub step: Step,
    /// The window is kept as it was.
    is_kept: Cell<bool>,
    began: Cell<Option<Instant>>,
    bar: RefCell<Option<Place>>,
    stage: RefCell<Option<Place>>,
}

/// Where the sleeve is, and how it looks there.
#[derive(Debug, Clone)]
struct Place {
    frame: Rectangle,
    look: Look,
}

#[derive(Debug, Clone)]
pub struct Look {
    pub picture: Option<image::Handle>,
    pub radius: f32,
    /// In radians.
    pub angle: f32,
    /// How far below it, how blurred and how strong its shadows are.
    pub shadows: &'static [[f32; 3]],
}

impl Crossing {
    pub fn go(&mut self) {
        self.step = Step::Leaving;
        self.is_kept.set(false);
    }

    pub fn arrive(&mut self) {
        self.step = Step::Arriving;
        self.began.set(None);
    }

    /// For when there is a video or only lyrics.
    pub fn no_sleeve_on_stage(&self) {
        self.stage.replace(None);
    }

    pub fn sleeve_in_bar<'a, Message: 'a>(
        &'a self,
        sleeve: Element<'a, Message>,
        look: Look,
    ) -> Element<'a, Message> {
        self.end(sleeve, look, &self.bar)
    }

    pub fn sleeve_on_stage<'a, Message: 'a>(
        &'a self,
        sleeve: Element<'a, Message>,
        look: Look,
    ) -> Element<'a, Message> {
        self.end(sleeve, look, &self.stage)
    }

    fn end<'a, Message: 'a>(
        &self,
        sleeve: Element<'a, Message>,
        look: Look,
        place: &'a RefCell<Option<Place>>,
    ) -> Element<'a, Message> {
        Element::new(End {
            sleeve,
            look,
            place,
            is_away: self.step != Step::Still,
        })
    }

    fn progress(&self) -> f32 {
        self.began.get().map_or(0.0, |began| {
            timed(EASE, began.elapsed().as_secs_f32() / LASTS.as_secs_f32())
        })
    }
}

/// One of the two places of the sleeve. It is not drawn there while it is on its way.
struct End<'a, Message> {
    sleeve: Element<'a, Message>,
    look: Look,
    place: &'a RefCell<Option<Place>>,
    is_away: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for End<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.sleeve.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.sleeve.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.sleeve.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.sleeve.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.sleeve.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.sleeve.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.sleeve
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
        self.sleeve.as_widget_mut().update(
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
        self.sleeve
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
        self.place.replace(Some(Place {
            frame: layout.bounds(),
            look: self.look.clone(),
        }));
        if !self.is_away || !can_fade(renderer) {
            self.sleeve
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
        self.sleeve
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

/// What lies over the whole window on the way, to the full screen player if it `opens`.
pub fn crossing_layer<'a, Message: Clone + 'a>(
    crossing: &'a Crossing,
    opens: bool,
    on_left: Message,
    on_arrived: Message,
) -> Option<Element<'a, Message>> {
    (crossing.step != Step::Still).then(|| {
        Element::new(Layer {
            crossing,
            opens,
            on_left,
            on_arrived,
        })
    })
}

struct Layer<'a, Message> {
    crossing: &'a Crossing,
    opens: bool,
    on_left: Message,
    on_arrived: Message,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Layer<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if !matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            return;
        }
        match self.crossing.step {
            Step::Still => {}
            // A message from here is answered before anything is drawn
            Step::Leaving if self.crossing.is_kept.get() || !can_fade(renderer) => {
                shell.publish(self.on_left.clone());
            }
            Step::Arriving if self.crossing.progress() >= 1.0 || !can_fade(renderer) => {
                shell.publish(self.on_arrived.clone());
            }
            Step::Leaving | Step::Arriving => shell.request_redraw(),
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        if !can_fade(renderer) {
            return;
        }
        let window = layout.bounds();
        let along = if self.crossing.step == Step::Leaving {
            keep(renderer, WINDOW, window);
            self.crossing.is_kept.set(true);
            0.0
        } else {
            let along = self.crossing.progress();
            if self.crossing.began.get().is_none() {
                // The first frame of the new look may take long, and the way starts after it
                self.crossing.began.set(Some(Instant::now()));
            }
            lay(renderer, WINDOW, window, 1.0 - along);
            along
        };
        let (bar, stage) = (self.crossing.bar.borrow(), self.crossing.stage.borrow());
        let (from, to) = if self.opens {
            (&bar, &stage)
        } else {
            (&stage, &bar)
        };
        let to = to.as_ref().filter(|_| self.crossing.step == Step::Arriving);
        renderer.with_layer(window, |renderer| {
            draw_sleeve(renderer, from.as_ref(), to, along);
        });
    }
}

/// Without a place to come from or to go to, the sleeve only fades.
fn draw_sleeve(renderer: &mut Renderer, from: Option<&Place>, to: Option<&Place>, along: f32) {
    let (Some(start), Some(end)) = (from.or(to), to.or(from)) else {
        return;
    };
    let is_on_its_way = from.is_some() && to.is_some();
    let mix = |a: f32, b: f32| a + (b - a) * along;
    let frame = Rectangle {
        x: mix(start.frame.x, end.frame.x),
        y: mix(start.frame.y, end.frame.y),
        width: mix(start.frame.width, end.frame.width),
        height: mix(start.frame.height, end.frame.height),
    };
    let share = |place: &Place| place.look.radius / place.frame.width.max(1.0);
    let radius = mix(share(start), share(end)) * frame.width;
    let angle = mix(turn(start.look.angle), turn(end.look.angle));
    let both = [
        from.map(|place| (place, 1.0 - along)),
        to.map(|place| (place, along)),
    ];

    for (place, strength) in both.iter().flatten() {
        let scale = frame.width / place.frame.width.max(1.0);
        for [below, blur, dark] in place.look.shadows {
            renderer.fill_quad(
                Quad {
                    bounds: frame,
                    border: border::rounded(radius),
                    shadow: Shadow {
                        color: Color::BLACK.scale_alpha(dark * strength),
                        offset: Vector::new(0.0, below * scale),
                        blur_radius: blur * scale,
                    },
                    snap: false,
                },
                Color::TRANSPARENT,
            );
        }
    }
    for (index, (place, strength)) in both.iter().flatten().enumerate() {
        // The second fades over the first, which is all there meanwhile
        let strength = if index == 0 && is_on_its_way {
            1.0
        } else {
            *strength
        };
        if let Some(picture) = &place.look.picture {
            draw_cover(renderer, picture, frame, radius, angle, strength);
        }
    }
}

/// The same angle between half a turn to the left and half a turn to the right.
fn turn(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shorter_way_round() {
        use std::f32::consts::{FRAC_PI_2, PI};
        assert!((turn(3.0 * FRAC_PI_2) + FRAC_PI_2).abs() < 1e-5);
        assert!((turn(0.3) - 0.3).abs() < 1e-5);
        assert!(turn(PI - 0.01) > 0.0 && turn(PI + 0.01) < 0.0);
    }

    #[test]
    fn a_way_starts_anew_each_time() {
        let mut crossing = Crossing::default();
        crossing.go();
        crossing.arrive();
        crossing.began.set(Some(Instant::now()));
        crossing.is_kept.set(true);
        crossing.go();
        assert_eq!(crossing.step, Step::Leaving);
        assert!(!crossing.is_kept.get());
        crossing.arrive();
        assert_eq!(crossing.progress(), 0.0);
    }
}

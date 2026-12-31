//! The curve of the equaliser with its ten handles, over what the music sounds like.

use iced::widget::canvas::{self, Path, Stroke, path};
use iced::{
    Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, alignment,
    mouse,
};
use std::time::{Duration, Instant};
use ytmusic_core::equaliser::{EQ_REACH, filters_for, lift_at};
use ytmusic_core::{EQ_FREQUENCIES, LEVEL_BANDS};

use crate::theme::{FONT_REGULAR, FONT_SEMIBOLD, Palette};

/// For the names of the bands, below the plot.
const NAMES: f32 = 24.0;
const SIDE: f32 = 14.0;
/// So many decibels more than a band can be moved.
const ROOM: f32 = 2.5;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const RATE: f64 = 48_000.0;

pub struct Equaliser {
    pub gains: [f32; 10],
    pub is_on: bool,
    /// How loud each part of the sound is, from low to high.
    pub levels: [f32; LEVEL_BANDS],
    pub palette: Palette,
}

/// Moving a handle says which one and to how many decibels, letting go of it says that it is done.
pub fn equaliser<'a, Message: Clone + 'a>(
    looks: Equaliser,
    height: f32,
    on_move: fn(usize, f32) -> Message,
    on_done: Message,
) -> Element<'a, Message> {
    canvas::Canvas::new(Program {
        looks,
        on_move,
        on_done,
    })
    .width(Length::Fill)
    .height(height)
    .into()
}

struct Program<Message> {
    looks: Equaliser,
    on_move: fn(usize, f32) -> Message,
    on_done: Message,
}

#[derive(Debug, Default)]
struct State {
    held: Option<usize>,
    over: Option<usize>,
    pressed: Option<(usize, Instant)>,
}

/// Where things are in a chart of this size.
#[derive(Clone, Copy)]
struct Plot {
    width: f32,
    height: f32,
}

impl Plot {
    const LOW: f32 = 22.0;
    const HIGH: f32 = 20_000.0;

    fn of(size: Size) -> Self {
        Self {
            width: size.width,
            height: size.height - NAMES,
        }
    }

    fn x_of(self, hertz: f32) -> f32 {
        let share = (hertz / Self::LOW).ln() / (Self::HIGH / Self::LOW).ln();
        SIDE + share * (self.width - 2.0 * SIDE)
    }

    fn hertz_at(self, x: f32) -> f32 {
        let share = (x - SIDE) / (self.width - 2.0 * SIDE);
        Self::LOW * (Self::HIGH / Self::LOW).powf(share)
    }

    fn y_of(self, gain: f32) -> f32 {
        self.height / 2.0 * (1.0 - gain / (EQ_REACH + ROOM))
    }

    /// In steps of half a decibel.
    fn gain_at(self, y: f32) -> f32 {
        let gain = (1.0 - 2.0 * y / self.height) * (EQ_REACH + ROOM);
        (gain.clamp(-EQ_REACH, EQ_REACH) * 2.0).round() / 2.0
    }

    fn band_at(self, at: Point) -> Option<usize> {
        const REACH: f32 = 24.0;
        let away = |hertz: f32| (self.x_of(hertz) - at.x).abs();
        let bands = EQ_FREQUENCIES.iter().map(|hertz| away(*hertz)).enumerate();
        let (band, away) = bands.min_by(|a, b| a.1.total_cmp(&b.1))?;
        (away <= REACH).then_some(band)
    }
}

impl<Message: Clone> canvas::Program<Message> for Program<Message> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let plot = Plot::of(bounds.size());
        let move_to = |band, gain| canvas::Action::publish((self.on_move)(band, gain));
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let band = plot.band_at(at)?;
                let now = Instant::now();
                let is_second = state.pressed.is_some_and(|(last, when)| {
                    last == band && now.duration_since(when) < DOUBLE_CLICK
                });
                if is_second {
                    state.pressed = None;
                    state.held = None;
                    return Some(move_to(band, 0.0).and_capture());
                }
                state.pressed = Some((band, now));
                state.held = Some(band);
                // The second press of a double click must not move it first
                let is_at_handle = (plot.y_of(self.looks.gains[band]) - at.y).abs() < 8.0;
                if is_at_handle && self.looks.is_on {
                    return Some(canvas::Action::request_redraw().and_capture());
                }
                Some(move_to(band, plot.gain_at(at.y)).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(band) = state.held {
                    let at = cursor.land().position()?;
                    let gain = plot.gain_at(at.y - bounds.y);
                    if gain == self.looks.gains[band] && self.looks.is_on {
                        return Some(canvas::Action::capture());
                    }
                    return Some(move_to(band, gain).and_capture());
                }
                let over = cursor.position_in(bounds).and_then(|at| plot.band_at(at));
                let is_new = over != state.over;
                state.over = over;
                is_new.then(canvas::Action::request_redraw)
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.held.take()?;
                Some(canvas::Action::publish(self.on_done.clone()).and_capture())
            }
            Event::Mouse(mouse::Event::CursorLeft) if state.held.is_none() => {
                state.over.take().map(|_| canvas::Action::request_redraw())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let p = self.looks.palette;
        let plot = Plot::of(bounds.size());
        let mut frame = canvas::Frame::new(renderer, bounds.size());

        let music = Path::new(|line| {
            line.move_to(Point::new(0.0, plot.height));
            for (band, level) in self.looks.levels.iter().enumerate() {
                let share = (band as f32 + 0.5) / LEVEL_BANDS as f32;
                let x = plot.x_of(36.0 * (15_000.0_f32 / 36.0).powf(share));
                let level = if level.is_finite() {
                    level.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                line.line_to(Point::new(x, plot.height * (1.0 - 0.86 * level.powf(1.5))));
            }
            line.line_to(Point::new(plot.width, plot.height));
            line.close();
        });
        frame.fill(&music, p.accent.scale_alpha(0.24));

        for gain in [EQ_REACH, 0.0, -EQ_REACH] {
            let y = plot.y_of(gain);
            let line = Path::line(Point::new(0.0, y), Point::new(plot.width, y));
            let strength = if gain == 0.0 { 0.20 } else { 0.09 };
            frame.stroke(&line, pen(p.ink.scale_alpha(strength), 1.0));
        }

        let gains = if self.looks.is_on {
            self.looks.gains
        } else {
            [0.0; 10]
        };
        let filters = filters_for(&gains, RATE);
        let curve = Path::new(|line: &mut path::Builder| {
            let steps = (plot.width / 5.0).ceil() as usize;
            for step in 0..=steps {
                let x = (step as f32 * 5.0).min(plot.width);
                let lift = lift_at(f64::from(plot.hertz_at(x)), &filters, RATE);
                let at = Point::new(x, plot.y_of(lift as f32));
                if step == 0 {
                    line.move_to(at);
                } else {
                    line.line_to(at);
                }
            }
        });
        let colour = if self.looks.is_on { p.accent } else { p.ink3 };
        frame.stroke(&curve, pen(colour, 3.0));

        for (band, (hertz, gain)) in EQ_FREQUENCIES.iter().zip(gains).enumerate() {
            let at = Point::new(plot.x_of(*hertz), plot.y_of(gain));
            let is_touched = state.held.or(state.over) == Some(band);
            let handle = Path::circle(at, 7.0);
            frame.fill(&handle, if is_touched { p.accent } else { p.ink });
            frame.stroke(&handle, pen(p.raise, 3.0));
            if is_touched {
                let sign = if gain > 0.0 { "+" } else { "" };
                let below = if gain > 8.0 { 18.0 } else { -18.0 };
                let mut value = label(format!("{sign}{gain}"), at.x, at.y + below, p.ink);
                value.font = FONT_SEMIBOLD;
                frame.fill_text(value);
            }
            let name = if *hertz < 1000.0 {
                format!("{hertz}")
            } else {
                format!("{}k", hertz / 1000.0)
            };
            frame.fill_text(label(name, at.x, plot.height + 14.0, p.ink3));
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.held.or(state.over).is_some() {
            mouse::Interaction::ResizingVertically
        } else {
            mouse::Interaction::default()
        }
    }
}

fn pen<'a>(color: Color, width: f32) -> Stroke<'a> {
    Stroke {
        line_join: canvas::LineJoin::Round,
        ..Stroke::default().with_color(color).with_width(width)
    }
}

fn label(content: String, x: f32, y: f32, color: Color) -> canvas::Text {
    canvas::Text {
        content,
        position: Point::new(x, y),
        color,
        size: Pixels(12.0),
        font: FONT_REGULAR,
        align_x: iced::advanced::text::Alignment::Center,
        align_y: alignment::Vertical::Center,
        ..canvas::Text::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canvas::Program as _;

    #[test]
    fn a_handle_is_where_its_gain_is() {
        let plot = Plot::of(Size::new(520.0, 214.0));
        for gain in [-12.0, -0.5, 0.0, 7.5, 12.0] {
            assert_eq!(plot.gain_at(plot.y_of(gain)), gain);
        }
        for (band, hertz) in EQ_FREQUENCIES.iter().enumerate() {
            let x = plot.x_of(*hertz);
            assert_eq!(plot.band_at(Point::new(x, 0.0)), Some(band));
            assert!((plot.hertz_at(x) / hertz - 1.0).abs() < 0.001);
        }
    }

    #[test]
    fn pulling_moves_a_band_and_two_clicks_put_it_back() {
        let looks = Equaliser {
            gains: [0.0; 10],
            is_on: false,
            levels: [0.0; LEVEL_BANDS],
            palette: Palette::default(),
        };
        let program = Program {
            looks,
            on_move: |band, gain| (band, gain),
            on_done: (99, 0.0),
        };
        let bounds = Rectangle::new(Point::new(10.0, 10.0), Size::new(520.0, 214.0));
        let plot = Plot::of(bounds.size());
        let mut state = State::default();
        let mut does = |event, y: f32| {
            let at = Point::new(10.0 + plot.x_of(1000.0), 10.0 + y);
            let cursor = mouse::Cursor::Available(at);
            let action = program.update(&mut state, &Event::Mouse(event), bounds, cursor);
            action.and_then(|action| action.into_inner().0)
        };
        let press = mouse::Event::ButtonPressed(mouse::Button::Left);
        let release = mouse::Event::ButtonReleased(mouse::Button::Left);
        let moved = mouse::Event::CursorMoved {
            position: Point::ORIGIN,
        };
        assert_eq!(does(press, plot.y_of(6.0)), Some((5, 6.0)));
        // Even past the edge of the chart
        assert_eq!(does(moved, -80.0), Some((5, 12.0)));
        assert_eq!(does(release, 0.0), Some((99, 0.0)));
        assert_eq!(does(press, plot.y_of(6.0)), Some((5, 0.0)));
        assert_eq!(does(release, 0.0), None);
    }
}

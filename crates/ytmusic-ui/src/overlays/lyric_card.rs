//! The dialog that makes a lyric card, as Electron's `LyricCard.vue`: the card itself on the left, and
//! the lines, the looks and what to do with it on the right.

use std::sync::Arc;

use ::image::{Rgba, RgbaImage};
use iced::advanced::widget::Operation;
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable, scroll_to};
use iced::advanced::widget::operation::{Outcome, Outcome::Chain};
use iced::border;
use iced::widget::{
    Column, Id, button, center, column, container, image, mouse_area, opaque, row, scrollable,
    space, stack, text,
};
use iced::{
    Alignment, Background, Color, ContentFit, Element, Length, Padding, Rectangle, Shadow, Theme,
    Vector,
};
use ytmusic_core::Lyrics;

use crate::card::{CARD, CardLook, MOST_LINES};
use crate::icons::{self, Icon};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_HEADING, FONT_SEMIBOLD, Palette, mix_oklab};
use crate::widgets::controls::icon_button;
use crate::widgets::scroll_bar;
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::tip::tip;

const LIST_ID: &str = "lyric-card-lines";
const CHOSEN_ID: &str = "lyric-card-chosen";
const PADDING: f32 = 24.0;
const GAP: f32 = 28.0;
const LOOK: f32 = 38.0;
/// The lines have so much room around their words, and reach so far past what is above and below them.
const REACH: f32 = 10.0;
/// The ring around the chosen look, and the gap between the two.
const RING: f32 = 4.0;

/// The card that someone is making. The track may change meanwhile, and the card does not.
#[derive(Debug, Clone)]
pub struct CardMaker {
    pub title: String,
    pub artist: String,
    pub sleeve: Option<Arc<RgbaImage>>,
    pub tint: Option<Arc<RgbaImage>>,
    pub lines: Vec<String>,
    /// The first and the last line on the card.
    pub chosen: (usize, usize),
    pub look: CardLook,
    /// Goes up with every change, so that an old picture does not take the place of a newer one.
    pub turn: u64,
    pub picture: Option<Arc<RgbaImage>>,
    /// The picture as large as it is shown, on the graphics card.
    pub shown: Option<image::Allocation>,
    /// The button of the look that has the colours of the sleeve.
    pub wheel: image::Handle,
}

impl CardMaker {
    /// None if there are no lines. `line` is one of the lyrics.
    pub fn new(lyrics: &Lyrics, line: Option<usize>, palette: Palette) -> Option<Self> {
        let lines = lines_of(lyrics);
        let start = lines.iter().position(|(place, _)| Some(*place) == line);
        let start = start.unwrap_or(0);
        (!lines.is_empty()).then(|| Self {
            title: String::new(),
            artist: String::new(),
            sleeve: None,
            tint: None,
            lines: lines.into_iter().map(|(_, line)| line).collect(),
            chosen: (start, start),
            look: CardLook::default(),
            turn: 0,
            picture: None,
            shown: None,
            wheel: wheel(palette),
        })
    }

    /// Takes a line beside the chosen ones to them, lets one at their end go, or starts anew.
    pub fn pick(&mut self, line: usize) {
        let (from, to) = self.chosen;
        self.chosen = if line < from && to - line < MOST_LINES {
            (line, to)
        } else if line > to && line - from < MOST_LINES {
            (from, line)
        } else if from != to && line == from {
            (from + 1, to)
        } else if from != to && line == to {
            (from, to - 1)
        } else {
            (line, line)
        };
    }

    pub fn text(&self) -> Vec<String> {
        self.lines[self.chosen.0..=self.chosen.1].to_vec()
    }
}

/// The lines that can be on a card, with their places in the lyrics.
pub fn lines_of(lyrics: &Lyrics) -> Vec<(usize, String)> {
    let sung = lyrics.lines.iter().map(|line| line.text.as_str());
    let plain = lyrics.plain.as_deref().unwrap_or_default().lines();
    let all: Vec<&str> = if lyrics.lines.is_empty() {
        plain.collect()
    } else {
        sung.collect()
    };
    let all = all.into_iter().map(str::trim).enumerate();
    all.filter(|(_, line)| !line.is_empty() && *line != "♪")
        .map(|(place, line)| (place, line.to_owned()))
        .collect()
}

/// How the dialog is divided.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    width: f32,
    most: f32,
    /// The card is above the rest.
    stacked: bool,
    card: f32,
    side: f32,
}

impl Plan {
    fn new(width: f32, height: f32) -> Self {
        let stacked = width <= 720.0;
        let most = height * 0.92;
        let whole = (width * 0.94).min(900.0);
        let inside = whole - PADDING * 2.0;
        let shape = CARD.0 as f32 / CARD.1 as f32;
        let (card, side) = if stacked {
            (inside, inside)
        } else {
            let share = (inside - GAP) / 21.0;
            (share * 11.0, share * 10.0)
        };
        let highest = if stacked {
            height * 0.38
        } else {
            most - PADDING * 2.0
        };
        Self {
            width: whole,
            most,
            stacked,
            card: card.min(highest * shape).floor(),
            side,
        }
    }

    fn card_height(self) -> f32 {
        (self.card * CARD.1 as f32 / CARD.0 as f32).round()
    }
}

/// How wide the card is shown.
pub fn shown_width(state: &UiState) -> f32 {
    Plan::new(state.viewport_w, state.viewport_h).card
}

pub fn lyric_card_overlay(state: &UiState) -> Option<Element<'_, UiMessage>> {
    let maker = state.card.as_ref()?;
    let p = state.shell_palette;
    let plan = Plan::new(state.viewport_w, state.viewport_h);

    let picture: Element<'_, UiMessage> = match &maker.shown {
        Some(shown) => image(shown.handle().clone())
            .width(plan.card)
            .height(plan.card_height())
            .content_fit(ContentFit::Fill)
            .border_radius(14.0)
            .into(),
        None => container(space())
            .width(plan.card)
            .height(plan.card_height())
            .style(move |_| container::Style {
                border: border::rounded(14.0),
                ..container::background(p.raise2)
            })
            .into(),
    };
    let side = |height| side(maker, height, plan.side, p);
    let body: Element<'_, UiMessage> = if plan.stacked {
        let below = (plan.most - PADDING * 2.0 - GAP - plan.card_height()).max(280.0);
        column![
            container(picture).center_x(Length::Fill),
            side(below.min(420.0))
        ]
        .spacing(GAP)
        .align_x(Alignment::Center)
        .into()
    } else {
        let share = plan.width - PADDING * 2.0 - GAP - plan.side;
        row![
            container(picture).center_x(share),
            side(plan.card_height().max(320.0).min(plan.most - PADDING * 2.0)),
        ]
        .spacing(GAP - REACH)
        .align_y(Alignment::Center)
        .into()
    };
    let dialog = container(body)
        .width(plan.width)
        .max_height(plan.most)
        .padding(Padding {
            left: if plan.stacked {
                PADDING - REACH
            } else {
                PADDING
            },
            right: PADDING - REACH,
            ..Padding::new(PADDING)
        })
        .clip(true)
        .style(move |_| container::Style {
            text_color: Some(p.ink),
            border: border::rounded(24.0),
            shadow: Shadow {
                color: Color::BLACK.scale_alpha(0.5),
                offset: Vector::new(0.0, 24.0),
                blur_radius: 80.0,
            },
            ..container::background(p.raise)
        });
    let behind = container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::background(Color::BLACK.scale_alpha(0.55)));
    let behind = opaque(mouse_area(behind).on_press(UiMessage::CloseCard));
    Some(stack![behind, center(opaque(dialog))].into())
}

fn side(maker: &CardMaker, height: f32, width: f32, p: Palette) -> Element<'_, UiMessage> {
    let words = column![
        text("Lyric card")
            .size(24.0)
            .font(FONT_HEADING)
            .line_height(1.2),
        text(format!("Pick up to {MOST_LINES} lines."))
            .size(14.0)
            .color(p.ink2),
    ];
    let close = icons::X.at(18.0, p.ink2).into();
    let close = tip(
        icon_button(close, 36.0, false, p, Some(UiMessage::CloseCard)),
        "Close",
        p,
    );
    let head = row![words.width(Length::Fill), close].align_y(Alignment::Start);

    let mut looks = row![].spacing(12.0 - RING * 2.0);
    for look in CardLook::ALL {
        looks = looks.push(tip(look_button(maker, look, p), look.name(), p));
    }

    let act = |icon: Icon, words, message| {
        let words = text(words).size(14.0).font(FONT_SEMIBOLD);
        let parts = row![icon.size(18.0), words].spacing(8.0);
        button(container(parts.align_y(Alignment::Center)).center_y(Length::Fill))
            .height(38.0)
            .padding([0.0, 18.0])
            .on_press(message)
    };
    let actions = row![
        act(icons::COPY_SIMPLE, "Copy image", UiMessage::CopyCard)
            .style(theme::primary_button_style(p)),
        act(icons::DOWNLOAD_SIMPLE, "Save image", UiMessage::SaveCard)
            .style(theme::secondary_button_style(p)),
    ]
    .spacing(10.0)
    .wrap();

    let inset = |part| container(part).padding([0.0, REACH]).width(Length::Fill);
    column![
        inset(Element::from(head)),
        lines(maker, p),
        inset(looks.into()),
        inset(actions.into()),
    ]
    .spacing(18.0)
    .width(width + REACH * 2.0)
    .height(height)
    .into()
}

fn lines(maker: &CardMaker, p: Palette) -> Element<'_, UiMessage> {
    let mut all = Column::new().width(Length::Fill);
    let (from, to) = maker.chosen;
    for (place, line) in maker.lines.iter().enumerate() {
        let is_chosen = (from..=to).contains(&place);
        let words = text(line)
            .size(16.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.25)
            .shaping(text::Shaping::Advanced)
            .wrapping(text::Wrapping::WordOrGlyph);
        let line = button(words)
            .width(Length::Fill)
            .padding([7.0, 10.0])
            .on_press(UiMessage::PickCardLine(place))
            .style(move |_: &Theme, status| {
                let is_over = matches!(status, button::Status::Hovered | button::Status::Pressed);
                let back = match (is_chosen, is_over) {
                    (true, _) => 0.15,
                    (false, true) => 0.09,
                    (false, false) => 0.0,
                };
                button::Style {
                    background: Some(p.ink.scale_alpha(back).into()),
                    text_color: if is_chosen { p.ink } else { p.ink2 },
                    border: border::rounded(9.0),
                    ..button::Style::default()
                }
            });
        let mut line = container(line);
        if place == from {
            line = line.id(CHOSEN_ID);
        }
        all = all.push(line);
    }
    let list = scrollable(all.padding(Padding::ZERO.right(scroll_bar::ROOM)))
        .id(LIST_ID)
        .direction(scroll_bar::over())
        .style(scroll_bar::style(p))
        .height(Length::Fill);
    // The words stand where those above and below do
    container(smooth(list))
        .height(Length::Fill)
        .width(Length::Fill)
        .into()
}

fn look_button(maker: &CardMaker, look: CardLook, p: Palette) -> Element<'_, UiMessage> {
    let is_chosen = maker.look == look;
    let fill = match look {
        CardLook::Sleeve => Color::TRANSPARENT,
        CardLook::Deep if p.dark => p.glow[0],
        CardLook::Deep => mix_oklab(Color::from_rgb8(0x16, 0x14, 0x15), p.glow[0], 0.55),
        CardLook::Bright => p.accent,
        CardLook::Paper => Color::from_rgb8(0xf4, 0xf1, 0xee),
    };
    let colours: Element<'_, UiMessage> = if look == CardLook::Sleeve {
        image(maker.wheel.clone()).width(LOOK).height(LOOK).into()
    } else {
        space().width(LOOK).height(LOOK).into()
    };
    let rim = container(space())
        .width(LOOK)
        .height(LOOK)
        .style(move |_| container::Style {
            border: border::rounded(LOOK / 2.0)
                .color(p.ink.scale_alpha(0.18))
                .width(1.0),
            ..container::Style::default()
        });
    let disc = container(colours).style(move |_| container::Style {
        background: Some(Background::Color(fill)),
        border: border::rounded(LOOK / 2.0),
        ..container::Style::default()
    });
    let whole = LOOK + RING * 2.0;
    button(container(stack![disc, rim]).center(whole))
        .padding(0.0)
        .on_press(UiMessage::LookOfCard(look))
        .style(move |_, _| button::Style {
            border: border::rounded(whole / 2.0).width(2.0).color(if is_chosen {
                p.ink
            } else {
                Color::TRANSPARENT
            }),
            ..button::Style::default()
        })
        .into()
}

/// A disc of the sleeve's colours (`conic-gradient(from 200deg, ...)`), three times as large as it is
/// shown.
fn wheel(p: Palette) -> image::Handle {
    const SIDE: u32 = LOOK as u32 * 3;
    let half = SIDE as f32 / 2.0;
    let colours = [
        p.accent,
        p.glow[0],
        Color::from_rgb8(0x18, 0x15, 0x16),
        p.accent,
    ];
    let disc = RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let (x, y) = (x as f32 + 0.5 - half, y as f32 + 0.5 - half);
        // Clockwise from the top
        let turned = x.atan2(-y).to_degrees() - 200.0;
        let along = turned.rem_euclid(360.0) / 360.0 * 3.0;
        let at = (along as usize).min(2);
        let mix = |a: f32, b: f32| a + (b - a) * (along - at as f32);
        let (from, to) = (colours[at], colours[at + 1]);
        let colour = Color {
            r: mix(from.r, to.r),
            g: mix(from.g, to.g),
            b: mix(from.b, to.b),
            a: (half - x.hypot(y) + 0.5).clamp(0.0, 1.0),
        };
        Rgba(colour.into_rgba8())
    });
    image::Handle::from_rgba(SIDE, SIDE, disc.into_raw())
}

/// Scrolls the lines so that the first chosen one is in the middle.
#[derive(Default)]
pub struct ShowChosenLine {
    list: Option<Rectangle>,
    line: Option<Rectangle>,
}

impl<T: 'static> Operation<T> for ShowChosenLine {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(CHOSEN_ID)) {
            self.line = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        _translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new(LIST_ID)) {
            self.list = Some(bounds);
        }
    }

    fn finish(&self) -> Outcome<T> {
        let Some((list, line)) = self.list.zip(self.line) else {
            return Outcome::None;
        };
        let y = line.center_y() - list.y - list.height / 2.0;
        let to = AbsoluteOffset {
            x: None,
            y: Some(y.max(0.0)),
        };
        Chain(Box::new(scroll_to(Id::new(LIST_ID), to)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::LyricLine;

    fn lyrics(lines: &[&str]) -> Lyrics {
        Lyrics {
            lines: lines
                .iter()
                .map(|&line| LyricLine {
                    text: line.to_owned(),
                    start_secs: 0.0,
                    end_secs: 0.0,
                })
                .collect(),
            plain: None,
            source: None,
            borrowed: false,
            unsure: false,
        }
    }

    fn maker(count: usize) -> CardMaker {
        let lines = vec!["la"; count];
        CardMaker::new(&lyrics(&lines), None, Palette::default()).unwrap()
    }

    #[test]
    fn it_starts_at_the_line_that_was_asked_for() {
        let words = lyrics(&["♪", "One", " ", "Two ", "Three"]);
        let maker = |line| CardMaker::new(&words, line, Palette::default()).unwrap();
        assert_eq!(maker(Some(3)).text(), ["Two"]);
        assert_eq!(maker(Some(0)).text(), ["One"]);
        assert_eq!(maker(None).lines, ["One", "Two", "Three"]);
        assert!(CardMaker::new(&lyrics(&["♪", ""]), None, Palette::default()).is_none());
    }

    #[test]
    fn lines_are_picked_as_in_electron() {
        let mut card = maker(20);
        let mut pick = |line| {
            card.pick(line);
            card.chosen
        };
        assert_eq!(pick(5), (0, 5));
        // A seventh is too much, so it starts anew
        assert_eq!(pick(6), (6, 6));
        assert_eq!(pick(8), (6, 8));
        assert_eq!(pick(4), (4, 8));
        assert_eq!(pick(4), (5, 8));
        assert_eq!(pick(8), (5, 7));
        assert_eq!(pick(6), (6, 6));
        assert_eq!(pick(6), (6, 6));
    }

    #[test]
    fn the_card_fits_into_every_window() {
        let wide = Plan::new(1600.0, 900.0);
        assert_eq!(
            (wide.width, wide.card, wide.card_height()),
            (900.0, 431.0, 539.0)
        );
        for (width, height) in [
            (1600.0, 500.0),
            (760.0, 700.0),
            (560.0, 420.0),
            (700.0, 1200.0),
        ] {
            let plan = Plan::new(width, height);
            assert!(plan.card_height() + PADDING * 2.0 <= height, "{plan:?}");
            assert!(plan.card <= plan.width - PADDING * 2.0, "{plan:?}");
        }
    }
}

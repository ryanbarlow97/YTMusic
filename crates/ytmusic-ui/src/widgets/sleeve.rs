//! A picture in a frame with round corners, as in Electron's `Cover.vue`.
//!
//! It shows once it can be drawn, and fades in if someone was waiting for it. Until then its frame is
//! tinted, or shows a stand-in.

use iced::advanced::image::{self as core_image, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget};
use iced::time::{Duration, Instant};
use iced::widget::{container, image};
use iced::{
    Background, Border, Color, ContentFit, Element, Event, Length, Point, Rectangle, Renderer,
    Size, Theme, border, mouse, window,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::Palette;

const FADE: Duration = Duration::from_millis(220);

/// What is there without a picture.
#[derive(Debug, Clone, Copy)]
pub struct Blank {
    pub glyph: Color,
    pub fill: Color,
}

impl Blank {
    pub const ON_BLACK: Self = Self {
        glyph: Color::from_rgba(1.0, 1.0, 1.0, 0.35),
        fill: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
    };

    pub fn on(palette: Palette) -> Self {
        Self {
            glyph: palette.ink3,
            fill: palette.ink.scale_alpha(0.08),
        }
    }
}

/// The picture at `url`, or the glyph for a person (`round`) or a song if there is none.
pub fn sleeve<'a, Message: 'a>(
    url: Option<&str>,
    size: Size,
    radius: border::Radius,
    round: bool,
    images: &ImageCache,
    blank: Blank,
) -> Element<'a, Message> {
    dim_sleeve(url, size, radius, round, images, blank, 1.0)
}

/// One that is drawn with less `strength`.
pub fn dim_sleeve<'a, Message: 'a>(
    url: Option<&str>,
    size: Size,
    radius: border::Radius,
    round: bool,
    images: &ImageCache,
    blank: Blank,
    strength: f32,
) -> Element<'a, Message> {
    build(url, None, size, radius, round, images, blank, strength)
}

/// A large one, which shows a smaller version of the picture or `before` until it is there.
pub fn large_sleeve<'a, Message: 'a>(
    url: Option<&str>,
    before: Option<&str>,
    size: Size,
    radius: border::Radius,
    images: &ImageCache,
    blank: Blank,
) -> Element<'a, Message> {
    let url = url.filter(|url| !url.is_empty());
    let settled = url
        .and_then(|url| images.get_ready(url))
        .is_some_and(|(_, came)| !fading(came, Instant::now()));
    let under = if settled {
        None
    } else {
        url.and_then(|url| images.stand_in(url)).or_else(|| {
            let before = before.filter(|before| Some(*before) != url)?;
            Some(images.get_ready(before)?.0)
        })
    };
    build(url, under, size, radius, false, images, blank, 1.0)
}

/// A round one, turned by `angle` radians.
pub fn turned_sleeve<'a, Message: 'a>(
    url: Option<&str>,
    side: f32,
    angle: f32,
    images: &ImageCache,
) -> Element<'a, Message> {
    let picture = url.and_then(|url| images.get_ready(url));
    Element::new(Sleeve {
        picture,
        under: None,
        size: Size::new(side, side),
        radius: border::radius(side / 2.0),
        fill: Blank::ON_BLACK.fill,
        angle,
        strength: 1.0,
    })
}

#[allow(clippy::too_many_arguments)]
fn build<'a, Message: 'a>(
    url: Option<&str>,
    under: Option<image::Handle>,
    size: Size,
    radius: border::Radius,
    round: bool,
    images: &ImageCache,
    blank: Blank,
    strength: f32,
) -> Element<'a, Message> {
    let picture = url
        .filter(|url| !url.is_empty())
        .and_then(|url| images.get_ready(url));
    let hopeless = url.is_none_or(|url| url.is_empty() || images.has_failed(url));
    if picture.is_none() && under.is_none() && hopeless {
        return nothing(size, radius, round, blank);
    }
    Element::new(Sleeve {
        picture,
        under,
        size,
        radius,
        fill: blank.fill,
        angle: 0.0,
        strength,
    })
}

fn nothing<'a, Message: 'a>(
    size: Size,
    radius: border::Radius,
    round: bool,
    blank: Blank,
) -> Element<'a, Message> {
    let side = size.width.min(size.height);
    let glyph = ((side * 0.3).clamp(16.0, 40.0) / 2.0).round() * 2.0;
    let glyph = if round {
        icons::USER.at(glyph, blank.glyph)
    } else {
        icons::MUSIC_NOTES.at(glyph, blank.glyph)
    };
    container(glyph)
        .center_x(Length::Fixed(size.width))
        .center_y(Length::Fixed(size.height))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(blank.fill)),
            border: Border {
                radius,
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

struct Sleeve {
    picture: Option<(image::Handle, Option<Instant>)>,
    under: Option<image::Handle>,
    size: Size,
    radius: border::Radius,
    fill: Color,
    angle: f32,
    strength: f32,
}

fn fading(came: Option<Instant>, now: Instant) -> bool {
    came.is_some_and(|came| now.duration_since(came) < FADE)
}

fn opacity(came: Option<Instant>, now: Instant) -> f32 {
    came.map_or(1.0, |came| {
        let along = now.duration_since(came).as_secs_f32() / FADE.as_secs_f32();
        1.0 - (1.0 - along.min(1.0)).powi(2)
    })
}

/// Iced's shader reads (top left, top right, bottom right, bottom left) as the corners across from them.
pub(crate) const fn image_radius(radius: border::Radius) -> border::Radius {
    border::Radius {
        top_left: radius.bottom_right,
        top_right: radius.bottom_left,
        bottom_right: radius.top_left,
        bottom_left: radius.top_right,
    }
}

/// Covers the frame, whatever the shape of the picture.
pub(super) fn draw_cover(
    renderer: &mut Renderer,
    picture: &image::Handle,
    frame: Rectangle,
    radius: impl Into<border::Radius>,
    angle: f32,
    opacity: f32,
) {
    let Some(size) = renderer.measure_image(picture) else {
        return;
    };
    let size = Size::new(size.width as f32, size.height as f32);
    let size = ContentFit::Cover.fit(size, frame.size());
    let place = Point::new(
        frame.center_x() - size.width / 2.0,
        frame.center_y() - size.height / 2.0,
    );
    renderer.draw_image(
        core_image::Image {
            handle: picture.clone(),
            border_radius: image_radius(radius.into()),
            filter_method: core_image::FilterMethod::default(),
            rotation: iced::Radians(angle),
            opacity,
            snap: angle == 0.0,
        },
        Rectangle::new(place, size),
        frame,
    );
}

impl Sleeve {
    fn draw_picture(
        &self,
        renderer: &mut Renderer,
        picture: &image::Handle,
        frame: Rectangle,
        opacity: f32,
    ) {
        let opacity = opacity * self.strength;
        draw_cover(renderer, picture, frame, self.radius, self.angle, opacity);
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Sleeve {
    fn size(&self) -> Size<Length> {
        Size::new(
            Length::Fixed(self.size.width),
            Length::Fixed(self.size.height),
        )
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, self.size.width, self.size.height)
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && let Some((_, came)) = self.picture
            && fading(came, *now)
        {
            shell.request_redraw();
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
        viewport: &Rectangle,
    ) {
        let frame = layout.bounds();
        if !frame.intersects(viewport) {
            return;
        }
        let opacity = self
            .picture
            .as_ref()
            .map_or(0.0, |(_, came)| opacity(*came, Instant::now()));
        if opacity < 1.0 {
            if let Some(under) = &self.under {
                self.draw_picture(renderer, under, frame, 1.0);
            } else {
                renderer.fill_quad(
                    Quad {
                        bounds: frame,
                        border: Border {
                            radius: self.radius,
                            ..Border::default()
                        },
                        ..Quad::default()
                    },
                    self.fill,
                );
            }
        }
        if let Some((handle, _)) = &self.picture {
            self.draw_picture(renderer, handle, frame, opacity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_waited_for_fades_in() {
        let now = Instant::now();
        assert_eq!(opacity(None, now), 1.0);
        assert!(!fading(None, now));

        let later = now + FADE / 2;
        assert!(opacity(Some(now), now) == 0.0 && fading(Some(now), now));
        assert!((0.5..1.0).contains(&opacity(Some(now), later)));
        assert_eq!(opacity(Some(now), now + FADE), 1.0);
        assert!(!fading(Some(now), now + FADE));
    }
}

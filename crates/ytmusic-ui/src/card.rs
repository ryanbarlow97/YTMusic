//! Draws a few lines of lyrics as a picture to share, as Electron's `card.ts` does.

use std::sync::Arc;

use iced::advanced::graphics::text::cosmic_text::{
    Buffer, Color as Ink, FontSystem, Metrics, Shaping, SwashCache, Wrap,
};
use iced::advanced::graphics::text::{font_system, to_attributes};
use iced::{Color, Font};
use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};

use crate::image_cache::generate_ambient_rgba;
use crate::theme::{FONT_BOLD, FONT_MEDIUM, FONT_TITLE, Seed, lch_to_color, seed_of, tokens_for};

pub const CARD: (u32, u32) = (1080, 1350);
/// So many lines fit on one.
pub const MOST_LINES: usize = 6;

const PAD: f32 = 84.0;
const SIDE: u32 = 188;
const CORNER: f32 = 20.0;
/// Of a line, and what is between two lines of the song on top of that, as shares of the letters' size.
const LINE: f32 = 1.08;
const BETWEEN: f32 = 0.34;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardLook {
    #[default]
    Sleeve,
    Deep,
    Bright,
    Paper,
}

impl CardLook {
    pub const ALL: [Self; 4] = [Self::Sleeve, Self::Deep, Self::Bright, Self::Paper];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Sleeve => "Sleeve colours",
            Self::Deep => "Deep",
            Self::Bright => "Bright",
            Self::Paper => "Paper",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Card {
    pub lines: Vec<String>,
    pub title: String,
    pub artist: String,
    pub sleeve: Option<Arc<RgbaImage>>,
    /// The small sleeve that the colours of the app come from too.
    pub tint: Option<Arc<RgbaImage>>,
    pub look: CardLook,
    /// The app is dark, which the bright look goes by.
    pub dark: bool,
}

/// Takes some milliseconds, so not for the thread that draws the window.
pub fn draw_card(card: &Card) -> RgbaImage {
    let sleeve = card.sleeve.as_deref();
    let tint = card.tint.as_deref().or(sleeve);
    let seed = tint.map_or(Seed::DEFAULT, seed_of);
    let (night, page) = (tokens_for(seed, true), tokens_for(seed, card.dark));
    let of = |colour| lch_to_color(colour, 1.0);
    let (back, ink) = match card.look {
        CardLook::Sleeve => (of(night.ground), Color::WHITE),
        CardLook::Deep => (of(night.glow), Color::WHITE),
        CardLook::Bright => (of(page.accent), of(page.on_accent)),
        CardLook::Paper => (
            Color::from_rgb8(0xf4, 0xf1, 0xee),
            Color::from_rgb8(0x19, 0x15, 0x14),
        ),
    };
    let (width, height) = CARD;
    let mut picture = match tint {
        Some(tint) if card.look == CardLook::Sleeve => light(tint),
        _ => RgbaImage::from_pixel(width, height, Rgba(back.into_rgba8())),
    };

    if let Some(sleeve) = sleeve {
        lay_sleeve(&mut picture, sleeve);
    }
    let beside = if sleeve.is_some() {
        PAD + SIDE as f32 + 34.0
    } else {
        PAD
    };
    let mut fonts = font_system().write().expect("The fonts are in use");
    let mut pen = Pen {
        fonts: fonts.raw(),
        glyphs: SwashCache::new(),
    };
    let (width, height, middle) = (width as f32, height as f32, PAD + SIDE as f32 / 2.0);
    let room = width - beside - PAD;
    // The letters of the fonts are a little closer together already
    let title = pen.clipped(&card.title, FONT_BOLD, 42.0, -0.8 / 42.0 + 0.003, room);
    pen.write(&mut picture, &title, beside, middle - 6.0, ink);
    let artist = pen.clipped(&card.artist, FONT_MEDIUM, 36.0, -0.8 / 36.0 + 0.003, room);
    let quiet = ink.scale_alpha(0.78);
    pen.write(&mut picture, &artist, beside, middle + 44.0, quiet);

    let (size, lines) = pen.fitted(
        &card.lines,
        width - PAD * 2.0,
        height - PAD * 2.0 - SIDE as f32 - 70.0,
    );
    let mut last = height - PAD - size * 0.12;
    for line in lines.iter().rev() {
        pen.write(&mut picture, line, PAD - size * 0.04, last, ink);
        last -= size * (LINE * rows(line) as f32 + BETWEEN);
    }
    picture
}

/// The sleeve, blurred and darkened, over the whole card.
fn light(sleeve: &RgbaImage) -> RgbaImage {
    let (width, height) = CARD;
    let (pixels, w, h) = generate_ambient_rgba(sleeve, sleeve.width(), sleeve.height(), 0.6, false);
    let glow = RgbaImage::from_raw(w, h, pixels).expect("The light has the size that it says");
    let part = h * width / height;
    let glow = imageops::crop_imm(&glow, (w - part) / 2, 0, part, h).to_image();
    let mut light = imageops::resize(&glow, width, height, FilterType::CatmullRom);
    for (_, y, pixel) in light.enumerate_pixels_mut() {
        let at = y as f32 / height as f32;
        let dark = if at < 0.55 {
            0.14 + 0.10 * at / 0.55
        } else {
            0.24 + 0.20 * (at - 0.55) / 0.45
        };
        for channel in &mut pixel.0[..3] {
            *channel = (f32::from(*channel) * (1.0 - dark)).round() as u8;
        }
        pixel.0[3] = 255;
    }
    light
}

fn lay_sleeve(picture: &mut RgbaImage, sleeve: &RgbaImage) {
    let side = sleeve.width().min(sleeve.height());
    let (x, y) = ((sleeve.width() - side) / 2, (sleeve.height() - side) / 2);
    let square = imageops::crop_imm(sleeve, x, y, side, side).to_image();
    let small = imageops::resize(&square, SIDE, SIDE, FilterType::CatmullRom);
    let half = SIDE as f32 / 2.0;
    for (x, y, pixel) in small.enumerate_pixels() {
        let past = |at: u32| (at as f32 + 0.5 - half).abs() - half + CORNER;
        let (across, down) = (past(x), past(y));
        let away = across.max(down).min(0.0) + across.max(0.0).hypot(down.max(0.0)) - CORNER;
        let there = (0.5 - away).clamp(0.0, 1.0) * f32::from(pixel.0[3]) / 255.0;
        let place = (x as i32 + PAD as i32, y as i32 + PAD as i32);
        blend(picture, place, [pixel.0[0], pixel.0[1], pixel.0[2]], there);
    }
}

fn blend(picture: &mut RgbaImage, (x, y): (i32, i32), colour: [u8; 3], there: f32) {
    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
        return;
    };
    if let Some(pixel) = picture.get_pixel_mut_checked(x, y) {
        for (under, over) in pixel.0.iter_mut().zip(colour) {
            let mixed = f32::from(*under) + (f32::from(over) - f32::from(*under)) * there;
            *under = mixed.round() as u8;
        }
    }
}

fn rows(text: &Buffer) -> usize {
    text.layout_runs().count()
}

fn widest(text: &Buffer) -> f32 {
    text.layout_runs().map(|run| run.line_w).fold(0.0, f32::max)
}

struct Pen<'a> {
    fonts: &'a mut FontSystem,
    glyphs: SwashCache,
}

impl Pen<'_> {
    /// `spacing` is a share of the size, and the text goes on below once it is wider than `width`.
    fn shaped(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        spacing: f32,
        width: Option<f32>,
    ) -> Buffer {
        let mut shaped = Buffer::new(self.fonts, Metrics::new(size, size * LINE));
        let wrap = width.map_or(Wrap::None, |_| Wrap::WordOrGlyph);
        shaped.set_wrap(self.fonts, wrap);
        shaped.set_size(self.fonts, width, None);
        let attributes = to_attributes(font).letter_spacing(spacing);
        shaped.set_text(self.fonts, text, &attributes, Shaping::Advanced, None);
        shaped.shape_until_scroll(self.fonts, false);
        shaped
    }

    /// One line that ends in dots where there is no more room.
    fn clipped(&mut self, text: &str, font: Font, size: f32, spacing: f32, room: f32) -> Buffer {
        let mut shaped = self.shaped(text, font, size, spacing, None);
        let mut kept = text;
        while widest(&shaped) > room
            && let Some((place, _)) = kept.char_indices().next_back()
        {
            kept = &kept[..place];
            let shorter = format!("{}…", kept.trim_end());
            shaped = self.shaped(&shorter, font, size, spacing, None);
        }
        shaped
    }

    /// The lines as large as there is room for.
    fn fitted(&mut self, lines: &[String], width: f32, height: f32) -> (f32, Vec<Buffer>) {
        let mut size = 116.0;
        // -0.03 in Electron, of which the font has 0.035
        let mut shaped: Vec<Buffer> = lines
            .iter()
            .map(|line| self.shaped(line, FONT_TITLE, size, 0.005, Some(width)))
            .collect();
        loop {
            let all: usize = shaped.iter().map(rows).sum();
            let tall = size * (LINE * all as f32 + BETWEEN * lines.len().saturating_sub(1) as f32);
            if size <= 36.0 || (tall <= height && shaped.iter().map(widest).all(|w| w <= width)) {
                return (size, shaped);
            }
            size -= 4.0;
            for line in &mut shaped {
                line.set_metrics(self.fonts, Metrics::new(size, size * LINE));
                line.shape_until_scroll(self.fonts, false);
            }
        }
    }

    /// With the last row of `text` standing on `last`.
    fn write(&mut self, picture: &mut RgbaImage, text: &Buffer, x: f32, last: f32, ink: Color) {
        let Some(bottom) = text.layout_runs().last().map(|run| run.line_y) else {
            return;
        };
        let [r, g, b, _] = ink.into_rgba8();
        for run in text.layout_runs() {
            for glyph in run.glyphs {
                let glyph = glyph.physical((x, last - bottom + run.line_y), 1.0);
                self.glyphs.with_pixels(
                    self.fonts,
                    glyph.cache_key,
                    Ink::rgb(r, g, b),
                    |x, y, colour| {
                        let there = f32::from(colour.a()) / 255.0 * ink.a;
                        if there > 0.0 {
                            let place = (glyph.x + x, glyph.y + y);
                            blend(picture, place, [colour.r(), colour.g(), colour.b()], there);
                        }
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    fn with_fonts() {
        let mut fonts = font_system().write().unwrap();
        for font in [
            include_bytes!("../../../assets/fonts/MonaSans-Title.ttf").as_slice(),
            include_bytes!("../../../assets/fonts/MonaSans-Bold.ttf"),
            include_bytes!("../../../assets/fonts/MonaSans-Medium.ttf"),
        ] {
            fonts.load_font(Cow::Borrowed(font));
        }
    }

    fn card(lines: &[&str], look: CardLook) -> Card {
        let sleeve = RgbaImage::from_fn(400, 400, |x, y| {
            Rgba([(x / 2) as u8, 60, 255 - (y / 2) as u8, 255])
        });
        Card {
            lines: lines.iter().map(|&line| line.to_owned()).collect(),
            title: "A title that is much too long for the room that there is beside it".into(),
            artist: "Someone, and someone else".into(),
            sleeve: Some(Arc::new(sleeve)),
            tint: None,
            look,
            dark: true,
        }
    }

    /// The rows that something is written on, from the left edge to where the letters end.
    fn written(picture: &RgbaImage, x: std::ops::Range<u32>) -> Vec<u32> {
        let back = *picture.get_pixel(10, 10);
        (0..CARD.1)
            .filter(|y| x.clone().any(|x| *picture.get_pixel(x, *y) != back))
            .collect()
    }

    #[test]
    fn words_stand_at_the_bottom_and_stay_on_the_card() {
        with_fonts();
        let short = draw_card(&card(&["Never gonna give you up"], CardLook::Paper));
        let rows = written(&short, 84..996);
        assert!(*rows.last().unwrap() < CARD.1 - 70);
        assert!(*rows.last().unwrap() > CARD.1 - 130);
        assert!(written(&short, 1000..1080).is_empty());
        assert!(written(&short, 0..70).is_empty());

        let line = "We have known each other for so long, your heart has been aching but";
        let full = draw_card(&card(&[line; MOST_LINES], CardLook::Paper));
        let words = written(&full, 84..996);
        // Not over the sleeve, which ends at 272
        let first = words.iter().find(|y| **y > 272).unwrap();
        assert!(*first > 330, "{first}");
        assert!(written(&full, 1000..1080).is_empty());
    }

    #[test]
    fn other_scripts_and_one_long_word_are_written_too() {
        with_fonts();
        for line in ["Абракадабра", "ooooooooooooooooooooooooooooooooooooooooo"] {
            let picture = draw_card(&card(&[line], CardLook::Deep));
            assert!(
                written(&picture, 84..996).iter().any(|y| *y > 900),
                "{line}"
            );
            assert!(written(&picture, 1000..1080).is_empty(), "{line}");
        }
    }

    #[test]
    fn looks_have_their_own_colours() {
        with_fonts();
        let corner = |look| *draw_card(&card(&["Hey"], look)).get_pixel(20, 1300);
        assert_eq!(corner(CardLook::Paper), Rgba([0xf4, 0xf1, 0xee, 255]));
        let all = CardLook::ALL.map(corner);
        for (place, one) in all.iter().enumerate() {
            assert!(all[place + 1..].iter().all(|other| other != one));
        }
        let mut bare = card(&["Hey"], CardLook::Sleeve);
        bare.sleeve = None;
        assert_eq!(draw_card(&bare).dimensions(), CARD);
    }

    /// `CARDS=<folder> cargo test -p ytmusic-ui cards_to_look_at -- --ignored`, with `sleeve.jpg` there.
    #[test]
    #[ignore = "makes pictures for a person to look at"]
    fn cards_to_look_at() {
        with_fonts();
        let folder = std::path::PathBuf::from(std::env::var("CARDS").unwrap());
        let sleeve = image::open(folder.join("sleeve.jpg")).unwrap().into_rgba8();
        for look in CardLook::ALL {
            let mut card = card(
                &["Never gonna give you up", "Never gonna let you down"],
                look,
            );
            card.title = "Never Gonna Give You Up".into();
            card.artist = "Rick Astley".into();
            card.sleeve = Some(Arc::new(sleeve.clone()));
            let began = std::time::Instant::now();
            let picture = draw_card(&card);
            println!("{look:?}: {:?}", began.elapsed());
            picture.save(folder.join(format!("{look:?}.png"))).unwrap();
        }
    }
}

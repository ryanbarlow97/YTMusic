//! Pictures made from a sleeve, as in Electron's `glow.ts` and `Feature.vue`.
//!
//! They are asked for like any other picture, with the address of the sleeve and a mark behind it.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::imageops;
use image::{DynamicImage, ImageBuffer, ImageEncoder, Rgba, RgbaImage};

/// The size and the blur of the light on a card, which is scaled up when it is shown.
const LIGHT: (u32, u32) = (60, 78);
const BLUR: f32 = 7.0;
const ZOOM: f32 = 1.24;
const SATURATION: f32 = 1.75;
const DIM: f32 = 0.54;
/// Room around the light, so that the blur also takes in what is just outside.
const MARGIN: u32 = 18;
const ART: u32 = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    /// The sleeve of a feature card, which runs out into its light.
    FeatureArt,
    /// The light on a feature card, darker behind its words.
    FeatureLight,
    /// The light on the best result of a search.
    LeadLight,
}

impl Made {
    const ALL: [Self; 3] = [Self::FeatureArt, Self::FeatureLight, Self::LeadLight];

    const fn mark(self) -> &'static str {
        match self {
            Self::FeatureArt => "#feature-art",
            Self::FeatureLight => "#feature-light",
            Self::LeadLight => "#lead-light",
        }
    }

    /// The address of this picture.
    pub fn of(self, sleeve: &str) -> String {
        format!("{sleeve}{}", self.mark())
    }

    /// What to make, and the address of the sleeve to make it from.
    pub fn split(url: &str) -> Option<(Self, &str)> {
        Self::ALL
            .into_iter()
            .find_map(|made| Some((made, url.strip_suffix(made.mark())?)))
    }

    /// Takes some milliseconds, so not for the thread that draws.
    pub fn paint(self, sleeve: &[u8]) -> Option<Vec<u8>> {
        let sleeve = image::load_from_memory(sleeve).ok()?.into_rgba8();
        if sleeve.width() == 0 || sleeve.height() == 0 {
            return None;
        }
        let made = match self {
            Self::FeatureArt => art(sleeve),
            Self::FeatureLight => light(sleeve, [0x1b, 0x17, 0x18], |_, y| {
                0.52 * ((y - 0.42) / (0.58 * 0.78)).clamp(0.0, 1.0)
            }),
            Self::LeadLight => light(sleeve, [0x24, 0x21, 0x22], |x, y| {
                // Along 165 degrees, from corner to corner
                let (sin, cos) = 165.0_f32.to_radians().sin_cos();
                let along = ((x - 0.5) * sin - (y - 0.5) * cos) / (sin.abs() + cos.abs()) + 0.5;
                0.14 + 0.42 * (along / 0.85).clamp(0.0, 1.0)
            }),
        };
        let mut png = Cursor::new(Vec::new());
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub)
            .write_image(
                made.as_raw(),
                made.width(),
                made.height(),
                image::ExtendedColorType::Rgba8,
            )
            .ok()?;
        Some(png.into_inner())
    }
}

fn art(sleeve: RgbaImage) -> RgbaImage {
    let mut art = DynamicImage::ImageRgba8(sleeve)
        .resize_to_fill(ART, ART, imageops::FilterType::CatmullRom)
        .into_rgba8();
    for (_, y, pixel) in art.enumerate_pixels_mut() {
        let down = (y as f32 + 0.5) / ART as f32;
        let shown = ((1.0 - down) / 0.18).clamp(0.0, 1.0);
        pixel[3] = (f32::from(pixel[3]) * shown).round() as u8;
    }
    art
}

/// `shade` says how dark it is at a place, from the top left to the bottom right.
fn light(sleeve: RgbaImage, behind: [u8; 3], shade: impl Fn(f32, f32) -> f32) -> RgbaImage {
    let (width, height) = LIGHT;
    let (from_w, from_h) = (sleeve.width() as f32, sleeve.height() as f32);
    let scale = ZOOM * (width as f32 / from_w).max(height as f32 / from_h);
    let small = imageops::resize(
        &sleeve,
        ((from_w * scale).round() as u32).max(1),
        ((from_h * scale).round() as u32).max(1),
        imageops::FilterType::Triangle,
    );
    // With its alpha multiplied in, as the blur mixes it with nothing at the edges
    let left = (i64::from(small.width()) - i64::from(width)) / 2 - i64::from(MARGIN);
    let top = (i64::from(small.height()) - i64::from(height)) / 2 - i64::from(MARGIN);
    let wide = ImageBuffer::from_fn(width + 2 * MARGIN, height + 2 * MARGIN, |x, y| {
        let at = |place: u32, start: i64| u32::try_from(i64::from(place) + start).ok();
        let pixel = at(x, left)
            .zip(at(y, top))
            .and_then(|(x, y)| small.get_pixel_checked(x, y));
        pixel.map_or(Rgba([0.0; 4]), |pixel| {
            let [r, g, b, a] = pixel.0.map(|part| f32::from(part) / 255.0);
            Rgba([r * a, g * a, b * a, a])
        })
    });
    let blurred = imageops::blur(&wide, BLUR);

    RgbaImage::from_fn(width, height, |x, y| {
        let Rgba([r, g, b, a]) = *blurred.get_pixel(x + MARGIN, y + MARGIN);
        let colour = [r, g, b].map(|part| if a > 0.0 { part / a } else { 0.0 });
        let grey = 0.213 * colour[0] + 0.715 * colour[1] + 0.072 * colour[2];
        let shown = 1.0
            - shade(
                (x as f32 + 0.5) / width as f32,
                (y as f32 + 0.5) / height as f32,
            );
        let part = |n: usize| {
            let vivid = (grey + (colour[n] - grey) * SATURATION).clamp(0.0, 1.0) * DIM;
            let mixed = vivid * a + f32::from(behind[n]) / 255.0 * (1.0 - a);
            (mixed * shown * 255.0).round() as u8
        };
        Rgba([part(0), part(1), part(2), 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeve(colour: [u8; 3]) -> Vec<u8> {
        let [r, g, b] = colour;
        let mut png = Cursor::new(Vec::new());
        RgbaImage::from_pixel(120, 90, Rgba([r, g, b, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    fn paint(made: Made, colour: [u8; 3]) -> RgbaImage {
        let png = made.paint(&sleeve(colour)).unwrap();
        image::load_from_memory(&png).unwrap().into_rgba8()
    }

    #[test]
    fn address_leads_back_to_the_sleeve() {
        for made in Made::ALL {
            let url = made.of("https://example.com/a=w400");
            assert_eq!(
                Made::split(&url),
                Some((made, "https://example.com/a=w400"))
            );
        }
        assert_eq!(Made::split("https://example.com/a=w400"), None);
    }

    #[test]
    fn feature_art_is_square_and_runs_out() {
        let art = paint(Made::FeatureArt, [200, 40, 90]);
        assert_eq!(art.dimensions(), (400, 400));
        assert_eq!(art.get_pixel(200, 320)[3], 255);
        assert!((120..136).contains(&art.get_pixel(200, 364)[3]));
        assert!(art.get_pixel(200, 399)[3] < 3);
    }

    #[test]
    fn light_has_the_colour_of_the_sleeve_and_is_dark_behind_the_words() {
        let light = paint(Made::FeatureLight, [200, 40, 90]);
        let middle = light.get_pixel(30, 25);
        // brightness(0.54) of a red that saturate() pushes to the limit
        assert!(
            (136..=139).contains(&middle[0]) && middle[1] < 8,
            "{middle:?}"
        );
        let words = light.get_pixel(30, 70);
        assert!((64..=68).contains(&words[0]), "{words:?}");
    }

    #[test]
    fn nothing_is_made_from_what_is_not_a_picture() {
        assert_eq!(Made::FeatureLight.paint(b"sorry"), None);
    }
}

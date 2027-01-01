//! Clean-room OKLCH adaptive color engine, two-swatch artwork seed extractor,
//! and Dark/Light glass surface palette for `ytmusic-ui`.
//!
//! All color synthesis happens in the perceptually uniform OKLCH space
//! (Björn Ottosson's OKLab polar representation) with binary-search sRGB
//! gamut clipping so hue stays stable across lightness shifts, and WCAG 2.1
//! relative-luminance contrast checks enforce legible foreground/background
//! pairings across the entire 360° hue wheel.

use std::borrow::Cow;

use iced::widget::{button, container, scrollable};
use iced::{Background, Border, Color, Shadow, Theme, Vector};
use image::RgbaImage;
use std::sync::{PoisonError, RwLock};
use ytmusic_core::AppearanceScheme;

use crate::stylesheet::{Own, Stylesheet};

/// The listener's own colours, which go before all others.
static OWN: RwLock<Option<Stylesheet>> = RwLock::new(None);

/// Takes effect with the next palette that is built.
pub fn use_stylesheet(sheet: Option<Stylesheet>) {
    *OWN.write().unwrap_or_else(PoisonError::into_inner) = sheet;
}

fn own_colours(dark: bool) -> Own {
    let own = *OWN.read().unwrap_or_else(PoisonError::into_inner);
    own.map_or_else(Own::default, |own| if dark { own.dark } else { own.light })
}

/// Mona Sans, made for this app by `assets/fonts/make.py`.
pub const SANS: iced::Font = iced::Font::with_name("YTMusic Sans");

/// The title of a page, in tight letters.
pub const FONT_TITLE: iced::Font = iced::Font {
    weight: iced::font::Weight::ExtraBold,
    ..iced::Font::with_name("YTMusic Sans Title")
};

/// The name of an album or an artist, as large as there is room for.
pub const FONT_HEADLINE: iced::Font = iced::Font {
    weight: iced::font::Weight::ExtraBold,
    ..iced::Font::with_name("YTMusic Sans Headline")
};

/// The heading of a part of a page.
pub const FONT_HEADING: iced::Font = iced::Font {
    weight: iced::font::Weight::ExtraBold,
    ..iced::Font::with_name("YTMusic Sans Heading")
};

/// What a coloured tile says.
pub const FONT_LABEL: iced::Font = iced::Font {
    weight: iced::font::Weight::ExtraBold,
    ..iced::Font::with_name("YTMusic Sans Label")
};

/// A number that is as large as a title.
pub const FONT_FIGURE: iced::Font = iced::Font {
    weight: iced::font::Weight::ExtraBold,
    ..iced::Font::with_name("YTMusic Sans Figure")
};

/// Regular weight (`400`).
pub const FONT_REGULAR: iced::Font = SANS;

/// Medium weight (`500`).
pub const FONT_MEDIUM: iced::Font = iced::Font {
    weight: iced::font::Weight::Medium,
    ..SANS
};

/// Semibold weight (`600`).
pub const FONT_SEMIBOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::Semibold,
    ..SANS
};

/// Bold weight (`700`).
pub const FONT_BOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::Bold,
    ..SANS
};

/// A single OKLCH `(hue, chroma)` swatch representing either the dominant cover
/// tone or a standout accent color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swatch {
    /// OKLCH hue angle in degrees in `[0.0, 360.0)`.
    pub h: f32,
    /// OKLCH chroma representing perceptual saturation.
    pub c: f32,
}

impl Swatch {
    /// Creates a swatch with hue angle `h` (degrees) and chroma `c`.
    #[must_use]
    pub const fn new(h: f32, c: f32) -> Self {
        Self { h, c }
    }

    /// Smoothly interpolates between `self` and `target` at factor `t` in `[0.0, 1.0]`,
    /// taking the shortest angular arc around the 360° hue circle and avoiding
    /// phantom hue sweeps when transitioning from/to a neutral swatch.
    #[must_use]
    pub fn lerp(self, target: Self, t: f32) -> Self {
        let t = sanitize_unit(t);
        let c0 = sanitize_non_negative(self.c);
        let c1 = sanitize_non_negative(target.c);
        let c = c0 + (c1 - c0) * t;

        let h = if c0 < 1e-4 && c1 >= 1e-4 {
            wrap_hue(target.h)
        } else if c1 < 1e-4 && c0 >= 1e-4 {
            wrap_hue(self.h)
        } else {
            let start = wrap_hue(self.h);
            let delta = shortest_hue_delta(start, wrap_hue(target.h));
            wrap_hue(start + delta * t)
        };

        Self { h, c }
    }
}

/// Two-swatch chromatic seed extracted from album artwork: a dominant `ground`
/// swatch for room/surface tinting paired with a standout `accent` swatch for
/// controls and highlights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seed {
    /// Dominant sleeve cover swatch driving `well`, `ground`, `raise`, `ink`, and `glow`.
    pub ground: Swatch,
    /// Standout accent swatch driving `accent`, `accent_hover`, and `on_accent`.
    pub accent: Swatch,
}

impl Seed {
    /// Neutral obsidian/paper ground (`c = 0`) paired with a warm coral accent
    /// (`h = 18°`, `c = 0.17`), shown while nothing has played yet.
    pub const DEFAULT: Self = Self {
        ground: Swatch { h: 12.0, c: 0.0 },
        accent: Swatch { h: 18.0, c: 0.17 },
    };

    /// Pure monochrome seed used for black-and-white or greyscale sleeves.
    pub const ACHROMATIC: Self = Self {
        ground: Swatch { h: 0.0, c: 0.0 },
        accent: Swatch { h: 0.0, c: 0.0 },
    };

    /// Smoothly interpolates both `ground` and `accent` swatches at factor `t` in `[0.0, 1.0]`.
    #[must_use]
    pub fn lerp(self, target: Self, t: f32) -> Self {
        Self {
            ground: self.ground.lerp(target.ground, t),
            accent: self.accent.lerp(target.accent, t),
        }
    }

    /// The colours of a sleeve that has one.
    #[must_use]
    pub const fn plain(h: f32, c: f32) -> Self {
        Self {
            ground: Swatch { h, c },
            accent: Swatch {
                h,
                c: if c > 0.09 { c } else { 0.09 },
            },
        }
    }

    #[must_use]
    pub fn is_vivid(self) -> bool {
        self.ground.c >= 0.085 || self.accent.c >= 0.12
    }
}

impl Default for Seed {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// An in-gamut or raw OKLCH color triple `(L, C, H_deg)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lch {
    /// Perceptual lightness in `[0.0, 1.0]`.
    pub l: f32,
    /// Perceptual chroma (`>= 0.0`).
    pub c: f32,
    /// Hue angle in degrees in `[0.0, 360.0)`.
    pub h: f32,
}

/// Full gamut-fitted OKLCH semantic token table synthesized from a [`Seed`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub well: Lch,
    pub ground: Lch,
    pub raise: Lch,
    pub raise2: Lch,
    pub ink: Lch,
    pub ink2: Lch,
    pub ink3: Lch,
    pub accent: Lch,
    pub on_accent: Lch,
    pub glow: Lch,
}

impl Tokens {
    fn with(self, own: &Own) -> Self {
        let or = |own: Option<Color>, token| {
            own.map_or(token, |Color { r, g, b, .. }| {
                let (l, c, h) = srgb_to_oklch(r, g, b);
                Lch { l, c, h }
            })
        };
        Self {
            well: or(own.well, self.well),
            ground: or(own.ground, self.ground),
            raise: or(own.raise, self.raise),
            raise2: or(own.raise2, self.raise2),
            ink: or(own.ink, self.ink),
            ink2: or(own.ink2, self.ink2),
            ink3: or(own.ink3, self.ink3),
            accent: or(own.accent, self.accent),
            on_accent: or(own.on_accent, self.on_accent),
            glow: or(own.glow, self.glow),
        }
    }
}

/// Complete adaptive UI color palette for either Dark or Light glass themes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub seed: Seed,
    pub well: Color,
    pub ground: Color,
    pub surface: Color,
    pub raise: Color,
    pub raise2: Color,
    pub glass: Color,
    pub border: Color,
    pub border_strong: Color,
    pub ink: Color,
    pub ink2: Color,
    pub ink3: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub success: Color,
    pub glow: [Color; 3],
}

impl Default for Palette {
    fn default() -> Self {
        Self::build(Seed::DEFAULT, true)
    }
}

impl Palette {
    /// For something that is drawn with less `strength`, like `opacity` in CSS.
    #[must_use]
    pub fn faded(self, strength: f32) -> Self {
        let fade = |color: Color| color.scale_alpha(strength);
        Self {
            ink: fade(self.ink),
            ink2: fade(self.ink2),
            ink3: fade(self.ink3),
            accent: fade(self.accent),
            on_accent: fade(self.on_accent),
            glow: self.glow.map(fade),
            ..self
        }
    }

    /// For what lies on the accent colour.
    #[must_use]
    pub const fn on_the_accent(self) -> Self {
        Self {
            ink: self.on_accent,
            ink2: self.on_accent,
            ink3: self.on_accent,
            accent: self.on_accent,
            ..self
        }
    }

    /// Builds a full WCAG-verified Dark or Light palette.
    #[must_use]
    pub fn build(seed: Seed, dark: bool) -> Self {
        let clean = |swatch: Swatch| Swatch {
            h: wrap_hue(swatch.h),
            c: sanitize_non_negative(swatch.c),
        };
        let seed = Seed {
            ground: clean(seed.ground),
            accent: clean(seed.accent),
        };
        let own = own_colours(dark);
        let tokens = tokens_for(seed, dark).with(&own);
        let Swatch { h, c: ground_c } = seed.ground;
        let grey = ground_c < 0.012;
        let c = if grey {
            0.0
        } else {
            (ground_c * 0.12).clamp(0.006, 0.016)
        };

        let h_warm = wrap_hue(h + 32.0);
        let h_cool = wrap_hue(h - 32.0);

        let well = lch_to_color(tokens.well, 1.0);
        let ground = lch_to_color(tokens.ground, 1.0);
        let raise = lch_to_color(tokens.raise, 1.0);
        let raise2 = lch_to_color(tokens.raise2, 1.0);
        let ink = lch_to_color(tokens.ink, 1.0);
        let ink2 = lch_to_color(tokens.ink2, 1.0);
        let ink3 = lch_to_color(tokens.ink3, 1.0);
        let accent = lch_to_color(tokens.accent, 1.0);
        let on_accent = lch_to_color(tokens.on_accent, 1.0);
        let glow_primary = lch_to_color(tokens.glow, 1.0);
        // It lies between the two
        let own_surface =
            (own.ground.is_some() || own.raise.is_some()).then(|| mix_oklab(ground, raise, 0.5));

        if dark {
            let surface = own_surface.unwrap_or(oklch_to_color(0.20, c * 1.05, h, 1.0));
            let glass = raise.scale_alpha(0.94);
            let border = Color::from_rgba(1.0, 1.0, 1.0, 0.06);
            let border_strong = Color::from_rgba(1.0, 1.0, 1.0, 0.10);

            // `color-mix(in oklab, var(--accent) 88%, white)`
            let accent_hover = lch_to_color(
                Lch {
                    l: (tokens.accent.l * 0.88 + 0.12).min(0.98),
                    c: tokens.accent.c * 0.88,
                    h: tokens.accent.h,
                },
                1.0,
            );

            let danger = own.danger.unwrap_or(Color::from_rgb8(0xff, 0x7a, 0x68));
            let success = oklch_to_color(0.75, 0.16, 152.0, 1.0);

            let glow_c = if grey {
                0.0
            } else {
                (ground_c * 1.25).clamp(0.09, 0.19)
            };
            let glow = [
                glow_primary,
                oklch_to_color(0.42, glow_c * 0.85, h_warm, 1.0),
                oklch_to_color(0.38, glow_c * 0.75, h_cool, 1.0),
            ];

            Self {
                dark: true,
                seed,
                well,
                ground,
                surface,
                raise,
                raise2,
                glass,
                border,
                border_strong,
                ink,
                ink2,
                ink3,
                accent,
                accent_hover,
                on_accent,
                danger,
                success,
                glow,
            }
        } else {
            let surface = own_surface.unwrap_or(oklch_to_color(0.96, c * 0.8, h, 1.0));
            let glass = ground.scale_alpha(0.96);
            let border = Color::from_rgba(0.0, 0.0, 0.0, 0.05);
            let border_strong = Color::from_rgba(0.0, 0.0, 0.0, 0.10);

            // `color-mix(in oklab, var(--accent) 88%, black)`
            let accent_hover = lch_to_color(
                Lch {
                    l: (tokens.accent.l * 0.88).max(0.28),
                    c: tokens.accent.c * 0.88,
                    h: tokens.accent.h,
                },
                1.0,
            );

            let danger = own.danger.unwrap_or(Color::from_rgb8(0xc6, 0x36, 0x26));
            let success = oklch_to_color(0.48, 0.14, 152.0, 1.0);

            let glow_c = if grey {
                0.0
            } else {
                ground_c.clamp(0.08, 0.15)
            };
            let glow = [
                glow_primary,
                oklch_to_color(0.82, glow_c * 0.85, h_warm, 1.0),
                oklch_to_color(0.75, glow_c * 0.75, h_cool, 1.0),
            ];

            Self {
                dark: false,
                seed,
                well,
                ground,
                surface,
                raise,
                raise2,
                glass,
                border,
                border_strong,
                ink,
                ink2,
                ink3,
                accent,
                accent_hover,
                on_accent,
                danger,
                success,
                glow,
            }
        }
    }

    /// Always returns a Dark palette regardless of application appearance scheme.
    /// Intended for immersive surfaces such as Stage, Miniplayer, and dark hero cards.
    #[must_use]
    pub fn forced_dark(seed: Seed) -> Self {
        Self::build(seed, true)
    }

    /// Resolves a `Palette` from user appearance preferences and OS theme state.
    #[must_use]
    pub fn from_scheme(
        seed: Seed,
        scheme: AppearanceScheme,
        system_dark: bool,
        colour_from_artwork: bool,
    ) -> Self {
        let dark = match scheme {
            AppearanceScheme::Dark => true,
            AppearanceScheme::Light => false,
            AppearanceScheme::System => system_dark,
        };
        let effective_seed = if colour_from_artwork {
            seed
        } else {
            Seed::DEFAULT
        };
        Self::build(effective_seed, dark)
    }

    /// Builds a custom `iced::Theme` wired to this palette's core semantic tokens.
    #[must_use]
    pub fn iced_theme(&self) -> Theme {
        Theme::custom(
            "YTMusic",
            iced::theme::Palette {
                background: self.well,
                text: self.ink,
                primary: self.accent,
                success: self.success,
                warning: self.accent,
                danger: self.danger,
            },
        )
    }
}

/// Synthesizes the full set of gamut-fitted OKLCH semantic tokens from a
/// [`Seed`] for Dark (`dark = true`) or Light (`dark = false`) themes.
#[must_use]
pub fn tokens_for(seed: Seed, dark: bool) -> Tokens {
    let h = wrap_hue(seed.ground.h);
    let ground_c = sanitize_non_negative(seed.ground.c);
    let grey = ground_c < 0.012;

    let ah = wrap_hue(seed.accent.h);
    let accent_c = sanitize_non_negative(seed.accent.c);
    let grey_accent = accent_c < 0.03;

    // Yellows need more light than reds and blues before they stop looking muddy.
    let lift = 0.10 * (ah - 110.0).to_radians().cos().max(0.0);

    let c = if grey {
        0.0
    } else {
        (ground_c * 0.12).clamp(0.006, 0.016)
    };

    if !dark {
        return Tokens {
            well: fit_oklch(Lch {
                l: 0.915,
                c: c * 1.4,
                h,
            }),
            ground: fit_oklch(Lch {
                l: 0.982,
                c: c * 0.5,
                h,
            }),
            raise: fit_oklch(Lch { l: 0.94, c, h }),
            raise2: fit_oklch(Lch {
                l: 0.895,
                c: c * 1.3,
                h,
            }),
            ink: fit_oklch(Lch { l: 0.19, c, h }),
            ink2: fit_oklch(Lch { l: 0.40, c, h }),
            ink3: fit_oklch(Lch { l: 0.475, c, h }),
            accent: fit_oklch(Lch {
                l: 0.50,
                c: if grey_accent {
                    0.0
                } else {
                    accent_c.clamp(0.12, 0.20)
                },
                h: ah,
            }),
            on_accent: fit_oklch(Lch {
                l: 0.99,
                c: 0.0,
                h: ah,
            }),
            glow: fit_oklch(Lch {
                l: 0.78,
                c: if grey {
                    0.0
                } else {
                    ground_c.clamp(0.08, 0.15)
                },
                h,
            }),
        };
    }

    // The room itself is close to black, so the sleeves are the brightest things in it.
    Tokens {
        well: fit_oklch(Lch {
            l: 0.115,
            c: c * 0.8,
            h,
        }),
        ground: fit_oklch(Lch { l: 0.165, c, h }),
        raise: fit_oklch(Lch {
            l: 0.235,
            c: c * 1.1,
            h,
        }),
        raise2: fit_oklch(Lch {
            l: 0.30,
            c: c * 1.2,
            h,
        }),
        ink: fit_oklch(Lch {
            l: 0.985,
            c: c * 0.2,
            h,
        }),
        ink2: fit_oklch(Lch { l: 0.77, c, h }),
        ink3: fit_oklch(Lch { l: 0.65, c, h }),
        accent: fit_oklch(Lch {
            l: if grey_accent { 0.95 } else { 0.76 + lift },
            c: if grey_accent {
                0.0
            } else {
                accent_c.clamp(0.13, 0.20)
            },
            h: ah,
        }),
        on_accent: fit_oklch(Lch {
            l: 0.14,
            c: if grey_accent { 0.0 } else { 0.03 },
            h: ah,
        }),
        glow: fit_oklch(Lch {
            l: 0.46,
            c: if grey {
                0.0
            } else {
                (ground_c * 1.25).clamp(0.09, 0.19)
            },
            h,
        }),
    }
}

/// The colour that covers a sleeve, and the colour that stands out from it, as in Electron's `palette.ts`.
#[must_use]
pub fn seed_of(sleeve: &RgbaImage) -> Seed {
    /// Into how many pixels each way a sleeve is shrunk before its colours are counted.
    const SAMPLE: u32 = 40;

    let (width, height) = sleeve.dimensions();
    if width == 0 || height == 0 {
        return Seed::DEFAULT;
    }
    let side = width.min(height) as f32;
    // Video stills are letterboxed, so only the middle square counts
    let crop = if width > height { side * 0.74 } else { side };
    let (left, top) = ((width as f32 - crop) / 2.0, (height as f32 - crop) / 2.0);

    // As the browser's canvas does it: halved until it is less than twice too large, and then taken from
    // between the pixels
    let mut step = crop / SAMPLE as f32;
    let mut scale = 1.0;
    let mut picture = Cow::Borrowed(sleeve);
    while step >= 2.0 {
        picture = Cow::Owned(halved(&picture));
        step /= 2.0;
        scale /= 2.0;
    }
    let mut pixels = Vec::with_capacity((SAMPLE * SAMPLE) as usize);
    for y in 0..SAMPLE {
        for x in 0..SAMPLE {
            pixels.push(between(
                &picture,
                left * scale + (x as f32 + 0.5) * step - 0.5,
                top * scale + (y as f32 + 0.5) * step - 0.5,
            ));
        }
    }
    seed_from(&pixels)
}

fn halved(picture: &RgbaImage) -> RgbaImage {
    let (width, height) = picture.dimensions();
    RgbaImage::from_fn((width / 2).max(1), (height / 2).max(1), |x, y| {
        let at = |right: u32, down: u32| {
            let (x, y) = (
                (2 * x + right).min(width - 1),
                (2 * y + down).min(height - 1),
            );
            picture.get_pixel(x, y)
        };
        let four = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
        image::Rgba(std::array::from_fn(|part| {
            let sum: u32 = four.iter().map(|pixel| u32::from(pixel[part])).sum();
            ((sum + 2) / 4) as u8
        }))
    })
}

/// The colour at a place between the middles of four pixels.
fn between(picture: &RgbaImage, x: f32, y: f32) -> [f32; 4] {
    let (width, height) = picture.dimensions();
    let near = |at: f32, size: u32| {
        let at = at.clamp(0.0, (size - 1) as f32);
        let first = at.floor() as u32;
        (first, (first + 1).min(size - 1), at.fract())
    };
    let (left, right, along) = near(x, width);
    let (top, bottom, down) = near(y, height);
    std::array::from_fn(|part| {
        let at = |x, y| f32::from(picture.get_pixel(x, y)[part]);
        let above = at(left, top) + (at(right, top) - at(left, top)) * along;
        let below = at(left, bottom) + (at(right, bottom) - at(left, bottom)) * along;
        (above + (below - above) * down).round()
    })
}

fn seed_from(pixels: &[[f32; 4]]) -> Seed {
    const NEUTRAL_CHROMA: f32 = 0.035;
    const BUCKETS: usize = 24;

    #[derive(Clone, Copy, Default)]
    struct Bucket {
        count: u32,
        chroma: f32,
        x: f32,
        y: f32,
    }

    let mut buckets = [Bucket::default(); BUCKETS];
    let mut total: u32 = 0;
    let mut coloured: u32 = 0;
    for [r, g, b, a] in pixels {
        if *a < 200.0 {
            continue;
        }
        total += 1;
        let (l, c, hue) = srgb_to_oklch(r / 255.0, g / 255.0, b / 255.0);
        // Near black and near white carry a hue that nobody sees
        if c >= NEUTRAL_CHROMA && (0.16..=0.97).contains(&l) {
            coloured += 1;
            let at = ((hue / 360.0) * BUCKETS as f32).floor() as usize % BUCKETS;
            let bucket = &mut buckets[at];
            bucket.count += 1;
            bucket.chroma += c;
            bucket.x += hue.to_radians().cos();
            bucket.y += hue.to_radians().sin();
        }
    }
    if total == 0 {
        return Seed::DEFAULT;
    }

    #[derive(Clone, Copy)]
    struct Share {
        share: f32,
        c: f32,
        h: f32,
    }
    let shares: Vec<Share> = buckets
        .iter()
        .filter(|bucket| bucket.count > 0)
        .map(|bucket| Share {
            share: bucket.count as f32 / total as f32,
            c: bucket.chroma / bucket.count as f32,
            h: wrap_hue(bucket.y.atan2(bucket.x).to_degrees()),
        })
        .collect();
    // The first of those that are alike
    let first_best = |of: &[Share], score: fn(&Share) -> f32| {
        of.iter()
            .rev()
            .max_by(|a, b| score(a).total_cmp(&score(b)))
            .copied()
    };
    let coloured = coloured as f32 / total as f32;
    let Some(cover) =
        first_best(&shares, |s| s.share * (0.25 + s.c * 5.0)).filter(|_| coloured >= 0.04)
    else {
        return Seed::ACHROMATIC;
    };
    let others: Vec<Share> = shares
        .iter()
        .filter(|s| s.share > 0.012 && hue_gap(s.h, cover.h) > 38.0)
        .copied()
        .collect();
    let standout = first_best(&others, |s| s.c * s.share.powf(0.35)).filter(|s| s.c > 0.05);

    let mostly_grey = coloured < 0.16;
    Seed {
        ground: Swatch {
            h: cover.h,
            c: if mostly_grey { cover.c * 0.3 } else { cover.c },
        },
        accent: match standout {
            Some(s) => Swatch { h: s.h, c: s.c },
            None => Seed::plain(cover.h, cover.c).accent,
        },
    }
}

/// Lowers chroma via 18-step binary search until `colour` exists inside sRGB
/// gamut while keeping its perceptual lightness `l` and hue `h` constant.
#[must_use]
pub fn fit_oklch(colour: Lch) -> Lch {
    let l = sanitize_unit(colour.l);
    let c = sanitize_non_negative(colour.c);
    let h = wrap_hue(colour.h);

    if c <= 1e-6 || l <= 0.0 || l >= 1.0 {
        return Lch { l, c: 0.0, h };
    }

    let (r, g, b) = oklch_to_linear_rgb(l, c, h);
    if in_srgb_gamut(r, g, b) {
        return Lch { l, c, h };
    }

    let mut low = 0.0_f32;
    let mut high = c;
    for _ in 0..18 {
        let mid = 0.5 * (low + high);
        let (mr, mg, mb) = oklch_to_linear_rgb(l, mid, h);
        if in_srgb_gamut(mr, mg, mb) {
            low = mid;
        } else {
            high = mid;
        }
    }

    Lch { l, c: low, h }
}

/// Converts an [`Lch`] value and `alpha` into an in-gamut sRGB `iced::Color`.
#[must_use]
pub fn lch_to_color(colour: Lch, alpha: f32) -> Color {
    oklch_to_color(colour.l, colour.c, colour.h, alpha)
}

/// Converts OKLCH `(l, c, h_deg)` and `alpha` into an in-gamut sRGB `iced::Color`.
///
/// Out-of-gamut colors are mapped back into sRGB via binary search along chroma
/// while holding perceptual lightness `l` and hue `h_deg` constant.
#[must_use]
pub fn oklch_to_color(l: f32, c: f32, h_deg: f32, alpha: f32) -> Color {
    let l = sanitize_unit(l);
    let c = sanitize_non_negative(c);
    let h = wrap_hue(h_deg);
    let a = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };

    if l <= 0.0 {
        return Color::from_rgba(0.0, 0.0, 0.0, a);
    }
    if l >= 1.0 {
        return Color::from_rgba(1.0, 1.0, 1.0, a);
    }
    if c <= 1e-6 {
        let gray = linear_to_srgb(l * l * l);
        return Color::from_rgba(gray, gray, gray, a);
    }

    let fitted = fit_oklch(Lch { l, c, h });
    let (r, g, b) = oklch_to_linear_rgb(fitted.l, fitted.c, fitted.h);

    Color::from_rgba(linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), a)
}

/// Converts normalized sRGB `(r, g, b)` in `[0.0, 1.0]` into OKLCH `(L, C, H_deg)`.
#[must_use]
pub fn srgb_to_oklch(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);

    let l_cone = 0.412_221_47 * lr + 0.536_332_55 * lg + 0.051_445_99 * lb;
    let m_cone = 0.211_903_5 * lr + 0.680_699_5 * lg + 0.107_396_96 * lb;
    let s_cone = 0.088_302_46 * lr + 0.281_718_84 * lg + 0.629_978_7 * lb;

    let l_ = l_cone.cbrt();
    let m_ = m_cone.cbrt();
    let s_ = s_cone.cbrt();

    let l = 0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_;
    let a = 1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_;
    let b_lab = 0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_;

    let c = a.hypot(b_lab);
    let h = if c < 1e-6 {
        0.0
    } else {
        wrap_hue(b_lab.atan2(a).to_degrees())
    };

    (l.clamp(0.0, 1.0), c.max(0.0), h)
}

/// `color-mix(in oklab, b share, a)` of two opaque colours.
#[must_use]
pub fn mix_oklab(a: Color, b: Color, share: f32) -> Color {
    let lab = |colour: Color| {
        let (l, c, h) = srgb_to_oklch(colour.r, colour.g, colour.b);
        let (sin, cos) = h.to_radians().sin_cos();
        [l, c * cos, c * sin]
    };
    let (a, b) = (lab(a), lab(b));
    let [l, x, y] = std::array::from_fn(|at| a[at] + (b[at] - a[at]) * share);
    oklch_to_color(l, x.hypot(y), y.atan2(x).to_degrees(), 1.0)
}

/// Computes the WCAG 2.1 relative-luminance contrast ratio in `[1.0, 21.0]`.
#[must_use]
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Corner radius of the three panes of the main window.
pub const PANE_RADIUS: f32 = 16.0;

/// Translucent borderless glass pane style (`.pane` / `.view` parity) with a
/// `16px` radius, `p.ground` scaled by `opacity` (`0.72` for Sidebar/SidePanel,
/// `0.82` for the center view), and zero outer stroke so the floating panes sit
/// cleanly over the blurred room artwork glow.
#[must_use]
pub fn pane_style(p: Palette, opacity: f32) -> container::Style {
    let alpha = sanitize_unit(opacity);

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.ground.scale_alpha(alpha))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: PANE_RADIUS.into(),
        },
        ..container::Style::default()
    }
}

/// High-opacity floating glass surface style (`.glass` parity for Iced/wgpu
/// without CSS `backdrop-filter: blur`).
///
/// Uses rich high-opacity tinted glass (`p.raise @ 0.94` dark / `p.ground @ 0.96`
/// light) so scrolled content behind floating chrome (`PlayerDock`, `SoundPanel`,
/// `ContextMenu`, `SearchBox`, `CommandPalette`) never bleeds sharply through,
/// framed by a crisp `1px` specular `--rim` (`white @ 0.08` dark / `black @ 0.06`
/// light) and deep floating shadow (`0 18px 50px rgb(0 0 0 / 0.52)` dark / `0.20` light).
#[must_use]
pub fn glass_surface_style(p: Palette, radius: f32) -> container::Style {
    let bg = if p.dark {
        p.raise.scale_alpha(0.94)
    } else {
        p.ground.scale_alpha(0.96)
    };
    let rim = if p.dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.06)
    };
    let clean_radius = sanitize_non_negative(radius);
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.52 } else { 0.20 }),
        offset: Vector::new(0.0, 18.0),
        blur_radius: 50.0,
    };

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(bg)),
        border: Border {
            color: rim,
            width: 1.0,
            radius: clean_radius.into(),
        },
        shadow,
        ..container::Style::default()
    }
}

/// Detached `20px`-rounded floating glass style for `PlayerDock`.
#[must_use]
pub fn floating_dock_style(p: Palette) -> container::Style {
    glass_surface_style(p, 20.0)
}

/// Frosted glass container card style with a crisp specular `1px` rim and deep
/// floating shadow (delegates to [`glass_surface_style`]).
#[must_use]
pub fn glass_card_style(p: Palette, radius: f32) -> container::Style {
    glass_surface_style(p, radius)
}

/// Borderless pill-shaped filter / toggle chip button style.
///
/// Active pills invert to crisp `p.ink` fill with `p.well` text; inactive pills
/// use a subtle `p.ink` tint (`10%` rest, `18%` hover) with `p.ink` text.
pub fn pill_button_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        if active {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(p.ink)),
                    text_color: p.well,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.86))),
                    text_color: p.well,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.76))),
                    text_color: p.well,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.45))),
                    text_color: p.well.scale_alpha(0.65),
                    border,
                    ..button::Style::default()
                },
            }
        } else {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.10))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.18))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.24))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.06))),
                    text_color: p.ink3.scale_alpha(0.60),
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

/// Borderless inverted primary button (`.button.primary`: `19px` radius, `p.ink`
/// fill with `p.well` text, zero border).
pub fn primary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink)),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.86))),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.76))),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.45))),
                text_color: p.well.scale_alpha(0.65),
                border,
                ..button::Style::default()
            },
        }
    }
}

/// Borderless translucent secondary button (`.button`: `19px` radius, `p.ink @ 12%`
/// fill -> `20%` hover, `p.ink` text, zero border).
pub fn secondary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.12))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.20))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.26))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.06))),
                text_color: p.ink3.scale_alpha(0.60),
                border,
                ..button::Style::default()
            },
        }
    }
}

/// Borderless quiet icon/text button (`.button.quiet`: `19px` radius, transparent
/// rest with `p.ink2` text -> `p.ink @ 9%` wash and `p.ink` text on hover, zero border).
pub fn ghost_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

/// Borderless artwork-tinted call-to-action button (`.play-disc` parity) with
/// guaranteed `on_accent` contrast and floating shadow (`0 10px 26px`).
pub fn accent_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.35 } else { 0.18 }),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.accent)),
                text_color: p.on_accent,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.accent_hover)),
                text_color: p.on_accent,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.accent.scale_alpha(0.90))),
                text_color: p.on_accent,
                border,
                shadow: Shadow {
                    blur_radius: 14.0,
                    offset: Vector::new(0.0, 4.0),
                    ..shadow
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.accent.scale_alpha(0.45))),
                text_color: p.on_accent.scale_alpha(0.55),
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

/// Borderless destructive action button using the palette's `danger` token and accessible ink.
pub fn danger_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let on_danger = pick_on_accent(p.danger, 30.0);
    let danger_hover = if p.dark {
        oklch_to_color(0.79, 0.165, 29.5, 1.0)
    } else {
        oklch_to_color(0.49, 0.185, 30.2, 1.0)
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.danger)),
                text_color: on_danger,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(danger_hover)),
                text_color: on_danger,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(0.88))),
                text_color: on_danger,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(0.45))),
                text_color: on_danger.scale_alpha(0.55),
                border,
                ..button::Style::default()
            },
        }
    }
}

/// Auto-hiding floating pill scrollbar (`tokens.css` & `PageFrame.vue` parity):
/// completely invisible (`Color::TRANSPARENT`) at rest (`Active`), soft
/// `p.ink @ 0.20` on `Hovered`, and `p.ink @ 0.38` on `Dragged`, with an always
/// transparent rail and zero borders.
pub fn subtle_scrollable_style(
    p: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let hover_thumb = p.ink.scale_alpha(0.20);
    let drag_thumb = p.ink.scale_alpha(0.38);

    let make_rail = |thumb_color: Color, disabled: bool| scrollable::Rail {
        background: None,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        scroller: scrollable::Scroller {
            background: Background::Color(if disabled {
                Color::TRANSPARENT
            } else {
                thumb_color
            }),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
        },
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(p.glass),
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.45 } else { 0.16 }),
            offset: Vector::ZERO,
            blur_radius: 12.0,
        },
        icon: p.ink2,
    };

    move |_theme, status| {
        let (v_rail, h_rail) = match status {
            scrollable::Status::Active { .. } => (
                make_rail(Color::TRANSPARENT, true),
                make_rail(Color::TRANSPARENT, true),
            ),
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
                ..
            } => (
                make_rail(hover_thumb, is_vertical_scrollbar_disabled),
                make_rail(hover_thumb, is_horizontal_scrollbar_disabled),
            ),
            scrollable::Status::Dragged {
                is_horizontal_scrollbar_dragged,
                is_vertical_scrollbar_dragged,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    if is_vertical_scrollbar_dragged {
                        drag_thumb
                    } else {
                        hover_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_dragged {
                        drag_thumb
                    } else {
                        hover_thumb
                    },
                    is_horizontal_scrollbar_disabled,
                ),
            ),
        };

        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: v_rail,
            horizontal_rail: h_rail,
            gap: None,
            auto_scroll,
        }
    }
}

/// Completely invisible scrollbar style (`scrollbar-width: none` parity) for
/// Stage lyrics, SidePanel lyrics, and horizontal card shelves.
pub fn hidden_scrollable_style(
    palette: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let transparent_rail = scrollable::Rail {
        background: None,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        scroller: scrollable::Scroller {
            background: Background::Color(Color::TRANSPARENT),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 0.0.into(),
            },
        },
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(palette.glass),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.45 } else { 0.16 }),
            offset: Vector::ZERO,
            blur_radius: 12.0,
        },
        icon: palette.ink2,
    };

    move |_theme, _status| scrollable::Style {
        container: container::Style::default(),
        vertical_rail: transparent_rail,
        horizontal_rail: transparent_rail,
        gap: None,
        auto_scroll,
    }
}

// ---------------------------------------------------------------------------
// Internal color-space & contrast helpers
// ---------------------------------------------------------------------------

const MIN_WCAG_AA_TARGET: f32 = 4.6;

fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_non_negative(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

fn wrap_hue(deg: f32) -> f32 {
    if deg.is_finite() {
        deg.rem_euclid(360.0)
    } else {
        0.0
    }
}

fn shortest_hue_delta(from: f32, to: f32) -> f32 {
    let diff = (to - from).rem_euclid(360.0);
    if diff > 180.0 { diff - 360.0 } else { diff }
}

fn hue_gap(a: f32, b: f32) -> f32 {
    shortest_hue_delta(wrap_hue(a), wrap_hue(b)).abs()
}

fn srgb_to_linear(u: f32) -> f32 {
    let u = sanitize_unit(u);
    if u <= 0.04045 {
        u / 12.92
    } else {
        ((u + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(u: f32) -> f32 {
    let u = sanitize_unit(u);
    if u <= 0.003_130_8 {
        12.92 * u
    } else {
        (1.055 * u.powf(1.0 / 2.4) - 0.055).clamp(0.0, 1.0)
    }
}

fn oklch_to_linear_rgb(l: f32, c: f32, h_deg: f32) -> (f32, f32, f32) {
    let rad = h_deg.to_radians();
    let a = c * rad.cos();
    let b = c * rad.sin();

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_35 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    (r, g, b)
}

fn in_srgb_gamut(r: f32, g: f32, b: f32) -> bool {
    const EPS: f32 = 0.0005;
    (-EPS..=1.0 + EPS).contains(&r)
        && (-EPS..=1.0 + EPS).contains(&g)
        && (-EPS..=1.0 + EPS).contains(&b)
}

fn relative_luminance(c: Color) -> f32 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

/// Chooses the highest-contrast foreground ink (tinted near-black or crisp near-white,
/// stepping to pure black/white if needed) for a given fill color.
fn pick_on_accent(fill: Color, hue: f32) -> Color {
    let dark_tint = oklch_to_color(0.14, 0.03, hue, 1.0);
    let light_tint = oklch_to_color(0.99, 0.0, hue, 1.0);

    let dark_best = if contrast_ratio(fill, dark_tint) >= MIN_WCAG_AA_TARGET {
        dark_tint
    } else {
        Color::BLACK
    };
    let light_best = if contrast_ratio(fill, light_tint) >= MIN_WCAG_AA_TARGET {
        light_tint
    } else {
        Color::WHITE
    };

    if contrast_ratio(fill, dark_best) >= contrast_ratio(fill, light_best) {
        dark_best
    } else {
        light_best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeve(width: u32, height: u32, at: impl Fn(u32, u32) -> [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| image::Rgba(at(x, y)))
    }

    fn hue_of([r, g, b]: [u8; 3]) -> f32 {
        srgb_to_oklch(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        )
        .2
    }

    fn angular_distance(a: f32, b: f32) -> f32 {
        shortest_hue_delta(wrap_hue(a), wrap_hue(b)).abs()
    }

    #[test]
    fn mixing_starts_and_ends_at_the_two_colours() {
        let (a, b) = (Color::from_rgb8(131, 66, 63), Color::WHITE);
        for (share, wanted) in [(0.0, a), (1.0, b)] {
            let mixed = mix_oklab(a, b, share);
            assert!((mixed.r - wanted.r).abs() < 0.005, "{mixed:?}");
            assert!((mixed.g - wanted.g).abs() < 0.005, "{mixed:?}");
        }
        // As Chrome gives it for the lyrics card under the pointer
        assert!(mix_oklab(a, b, 0.12).r > a.r);
    }

    #[test]
    fn wcag_contrast_passes_around_full_hue_wheel_dark_and_light() {
        for step in 0..12 {
            let hue = (step as f32) * 30.0;
            for &chroma in &[0.0_f32, 0.04_f32, 0.14_f32, 0.22_f32] {
                let seed = Seed::plain(hue, chroma);

                for dark in [true, false] {
                    let p = Palette::build(seed, dark);

                    let ink_ground = contrast_ratio(p.ink, p.ground);
                    let ink_surface = contrast_ratio(p.ink, p.surface);
                    let well_ink = contrast_ratio(p.well, p.ink);
                    let on_accent_accent = contrast_ratio(p.on_accent, p.accent);
                    let accent_ground = contrast_ratio(p.accent, p.ground);
                    let danger_ground = contrast_ratio(p.danger, p.ground);

                    assert!(
                        ink_ground >= 4.5,
                        "ink/ground contrast {ink_ground:.2} < 4.5 (dark={dark}, hue={hue}, chroma={chroma})"
                    );
                    assert!(
                        ink_surface >= 4.5,
                        "ink/surface contrast {ink_surface:.2} < 4.5 (dark={dark}, hue={hue}, chroma={chroma})"
                    );
                    assert!(
                        well_ink >= 4.5,
                        "well/ink contrast {well_ink:.2} < 4.5 (dark={dark}, hue={hue}, chroma={chroma})"
                    );
                    assert!(
                        on_accent_accent >= 4.5,
                        "on_accent/accent contrast {on_accent_accent:.2} < 4.5 (dark={dark}, hue={hue}, chroma={chroma})"
                    );
                    assert!(
                        accent_ground >= 4.5,
                        "accent/ground contrast {accent_ground:.2} < 4.5 (dark={dark}, hue={hue}, chroma={chroma})"
                    );
                    assert!(
                        danger_ground >= 4.5,
                        "danger/ground contrast {danger_ground:.2} < 4.5 (dark={dark}, hue={hue}, chroma={chroma})"
                    );

                    if !dark {
                        assert!(
                            p.glass.a >= 0.94,
                            "light glass alpha {:.2} must be >= 0.94",
                            p.glass.a
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn tokens_for_matches_exact_oklch_lightness_and_yellow_lift() {
        let yellow_seed = Seed {
            ground: Swatch::new(240.0, 0.14),
            accent: Swatch::new(110.0, 0.18),
        };

        let dark = tokens_for(yellow_seed, true);
        assert!((dark.well.l - 0.115).abs() < 1e-5);
        assert!((dark.ground.l - 0.165).abs() < 1e-5);
        assert!((dark.raise.l - 0.235).abs() < 1e-5);
        assert!((dark.raise2.l - 0.30).abs() < 1e-5);
        assert!((dark.ink.l - 0.985).abs() < 1e-5);
        assert!((dark.ink2.l - 0.77).abs() < 1e-5);
        assert!((dark.ink3.l - 0.65).abs() < 1e-5);
        assert!((dark.accent.l - 0.86).abs() < 1e-5);
        assert!((dark.on_accent.l - 0.14).abs() < 1e-5);
        assert!((dark.glow.l - 0.46).abs() < 1e-5);
        assert!(angular_distance(dark.ground.h, 240.0) < 1e-4);
        assert!(angular_distance(dark.accent.h, 110.0) < 1e-4);

        let light = tokens_for(yellow_seed, false);
        assert!((light.well.l - 0.915).abs() < 1e-5);
        assert!((light.ground.l - 0.982).abs() < 1e-5);
        assert!((light.raise.l - 0.94).abs() < 1e-5);
        assert!((light.raise2.l - 0.895).abs() < 1e-5);
        assert!((light.ink.l - 0.19).abs() < 1e-5);
        assert!((light.ink2.l - 0.40).abs() < 1e-5);
        assert!((light.ink3.l - 0.475).abs() < 1e-5);
        assert!((light.accent.l - 0.50).abs() < 1e-5);
        assert!((light.on_accent.l - 0.99).abs() < 1e-5);
        assert!((light.glow.l - 0.78).abs() < 1e-5);
    }

    #[test]
    fn sleeve_gives_the_colour_that_covers_it_and_the_one_that_stands_out() {
        const NAVY: [u8; 3] = [24, 52, 138];
        const GOLD: [u8; 3] = [235, 178, 32];
        const RED: [u8; 3] = [210, 40, 60];
        let opaque = |[r, g, b]: [u8; 3]| [r, g, b, 255];

        let seed = seed_of(&sleeve(120, 120, |_, y| {
            opaque(if y < 96 { NAVY } else { GOLD })
        }));
        assert!(angular_distance(seed.ground.h, hue_of(NAVY)) < 3.0);
        assert!(angular_distance(seed.accent.h, hue_of(GOLD)) < 3.0);
        let p = Palette::build(seed, true);
        let (_, _, accent) = srgb_to_oklch(p.accent.r, p.accent.g, p.accent.b);
        assert!(angular_distance(accent, hue_of(GOLD)) < 3.0);
        assert!(contrast_ratio(p.accent, p.ground) >= 4.5);
        assert!(contrast_ratio(p.on_accent, p.accent) >= 4.5);

        // Mostly grey: the room stays calm, and what stands out does not
        let grey = seed_of(&sleeve(120, 120, |_, y| {
            opaque(if y < 12 { RED } else { [120, 120, 120] })
        }));
        assert!(grey.ground.c < grey.accent.c * 0.5 && grey.accent.c >= 0.15);
    }

    #[test]
    fn sleeve_of_one_colour_gives_that_colour() {
        for colour in [[220, 52, 40], [32, 98, 232], [18, 174, 112]] {
            let [r, g, b] = colour;
            let seed = seed_of(&sleeve(32, 32, |_, _| [r, g, b, 255]));
            assert!(seed.is_vivid());
            assert!(angular_distance(seed.ground.h, hue_of(colour)) < 3.0);
            assert_eq!(seed.ground.h, seed.accent.h);
        }
    }

    #[test]
    fn sleeve_without_colours_is_grey_and_without_pixels_is_unknown() {
        for grey in [8, 128, 252] {
            let seed = seed_of(&sleeve(24, 24, |_, _| [grey, grey, grey, 255]));
            assert_eq!(seed, Seed::ACHROMATIC);
        }
        let nothing = seed_of(&sleeve(16, 16, |_, _| [240, 20, 20, 0]));
        assert_eq!(nothing, Seed::DEFAULT);
        assert_eq!(seed_of(&RgbaImage::new(0, 0)), Seed::DEFAULT);
    }

    #[test]
    fn bars_of_a_video_still_do_not_count() {
        const INDIGO: [u8; 4] = [72, 64, 214, 255];
        const RED: [u8; 4] = [230, 30, 30, 255];
        let still = seed_of(&sleeve(160, 90, |x, y| {
            let inside = (47..113).contains(&x) && (12..78).contains(&y);
            if inside { INDIGO } else { RED }
        }));
        assert!(angular_distance(still.ground.h, hue_of([72, 64, 214])) < 3.0);
        assert_eq!(still.ground.h, still.accent.h);
    }

    #[test]
    fn sleeve_is_shrunk_as_the_browser_does_it() {
        // Checks of one pixel are gone once it was halved, and stripes of four are not
        let checks = |size: u32| {
            sleeve(120, 120, move |x, y| {
                if (x / size + y / size) % 2 == 0 {
                    [220, 40, 40, 255]
                } else {
                    [40, 160, 160, 255]
                }
            })
        };
        assert!(seed_of(&checks(1)).ground.c < seed_of(&checks(12)).ground.c * 0.6);
        let small = halved(&checks(1));
        assert_eq!(small.dimensions(), (60, 60));
        assert_eq!(small.get_pixel(7, 9), &image::Rgba([130, 100, 100, 255]));
    }

    #[test]
    fn seed_lerp_uses_shortest_arc_across_zero_boundary() {
        let from = Seed::plain(350.0, 0.10);
        let to = Seed::plain(10.0, 0.20);

        let mid = from.lerp(to, 0.5);
        assert!(
            angular_distance(mid.ground.h, 0.0) < 0.01,
            "expected midpoint near 0°, got {:.2}° (must not wrap through 180°)",
            mid.ground.h
        );
        assert!((mid.ground.c - 0.15).abs() < 1e-5);

        let quarter = from.lerp(to, 0.25);
        assert!(
            angular_distance(quarter.ground.h, 355.0) < 0.01,
            "expected 355°, got {:.2}°",
            quarter.ground.h
        );

        let reverse_mid = to.lerp(from, 0.5);
        assert!(
            angular_distance(reverse_mid.ground.h, 0.0) < 0.01,
            "reverse lerp expected midpoint near 0°, got {:.2}°",
            reverse_mid.ground.h
        );
    }

    #[test]
    fn oklch_gamut_clipping_preserves_hue_and_roundtrips() {
        // Out-of-gamut high chroma should stay perceptually faithful to its requested hue.
        for step in 0..12 {
            let target_h = (step as f32) * 30.0;
            let color = oklch_to_color(0.65, 0.35, target_h, 1.0);
            let (l, c, h) = srgb_to_oklch(color.r, color.g, color.b);
            assert!((l - 0.65).abs() < 0.01, "lightness drifted: {l}");
            assert!(c > 0.05, "chroma collapsed unexpectedly for hue {target_h}");
            assert!(
                angular_distance(h, target_h) < 1.5,
                "gamut clipping shifted hue from {target_h}° to {h}°"
            );
        }

        // Exact WCAG anchors
        assert!((contrast_ratio(Color::WHITE, Color::BLACK) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(Color::WHITE, Color::WHITE) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn scheme_resolution_and_forced_dark_behave_correctly() {
        let vivid_blue = Seed::plain(255.0, 0.19);

        let forced = Palette::forced_dark(vivid_blue);
        assert!(forced.dark);

        let sys_light = Palette::from_scheme(vivid_blue, AppearanceScheme::System, false, true);
        assert!(!sys_light.dark);
        assert_eq!(sys_light.seed.ground.h, 255.0);

        let no_tint = Palette::from_scheme(vivid_blue, AppearanceScheme::Dark, false, false);
        assert!(no_tint.dark);
        assert_eq!(no_tint.seed, Seed::DEFAULT);

        let theme = forced.iced_theme();
        assert_eq!(theme.palette().background, forced.well);
        assert_eq!(theme.palette().text, forced.ink);
        assert_eq!(theme.palette().primary, forced.accent);
        assert_eq!(theme.palette().danger, forced.danger);
        assert_eq!(theme.palette().success, forced.success);
    }

    #[test]
    fn default_seed_tokens_and_fonts_match_spec() {
        assert_eq!(
            Seed::DEFAULT,
            Seed {
                ground: Swatch { h: 12.0, c: 0.0 },
                accent: Swatch { h: 18.0, c: 0.17 },
            }
        );

        let dark = Palette::build(Seed::DEFAULT, true);
        assert!((dark.well.r - dark.well.g).abs() < 1e-5);
        assert!((dark.ground.r - dark.ground.b).abs() < 1e-5);
        assert_eq!(dark.glass, dark.raise.scale_alpha(0.94));
        assert_eq!(dark.border, Color::from_rgba(1.0, 1.0, 1.0, 0.06));
        assert_eq!(dark.border_strong, Color::from_rgba(1.0, 1.0, 1.0, 0.10));
        assert_eq!(dark.danger, Color::from_rgb8(0xff, 0x7a, 0x68));
        let (_, acc_c, acc_h) = srgb_to_oklch(dark.accent.r, dark.accent.g, dark.accent.b);
        assert!(acc_c >= 0.13, "default dark accent should be warm coral");
        assert!(angular_distance(acc_h, 18.0) < 2.0);
        assert!(contrast_ratio(dark.on_accent, dark.accent) >= 4.5);

        let light = Palette::build(Seed::DEFAULT, false);
        assert!((light.ground.r - light.ground.b).abs() < 1e-5);
        assert_eq!(light.glass, light.ground.scale_alpha(0.96));
        assert_eq!(light.border, Color::from_rgba(0.0, 0.0, 0.0, 0.05));
        assert_eq!(light.border_strong, Color::from_rgba(0.0, 0.0, 0.0, 0.10));
        assert_eq!(light.danger, Color::from_rgb8(0xc6, 0x36, 0x26));
        assert!(contrast_ratio(light.accent, light.ground) >= 4.5);
        assert!(contrast_ratio(light.on_accent, light.accent) >= 4.5);

        assert_eq!(SANS.family, iced::font::Family::Name("YTMusic Sans"));
        assert_eq!(FONT_REGULAR, SANS);
        assert_eq!(FONT_MEDIUM.weight, iced::font::Weight::Medium);
        assert_eq!(FONT_SEMIBOLD.weight, iced::font::Weight::Semibold);
        assert_eq!(FONT_BOLD.weight, iced::font::Weight::Bold);
    }

    #[test]
    fn glow_triad_and_style_builders_work_in_dark_and_light_modes() {
        let seed = Seed::plain(210.0, 0.16);

        for dark in [true, false] {
            let p = Palette::build(seed, dark);
            let theme = p.iced_theme();

            // Verify 3-color harmonious glow triad (h, h+32°, h-32°)
            let (_, _, h0) = srgb_to_oklch(p.glow[0].r, p.glow[0].g, p.glow[0].b);
            let (_, _, h1) = srgb_to_oklch(p.glow[1].r, p.glow[1].g, p.glow[1].b);
            let (_, _, h2) = srgb_to_oklch(p.glow[2].r, p.glow[2].g, p.glow[2].b);
            assert!(angular_distance(h0, 210.0) < 2.0);
            assert!(angular_distance(h1, 242.0) < 2.0);
            assert!(angular_distance(h2, 178.0) < 2.0);

            // Pane style (.pane / .view): borderless floating glass panes
            let pane = pane_style(p, 0.72);
            assert_eq!(pane.text_color, Some(p.ink));
            assert_eq!(
                pane.background,
                Some(Background::Color(p.ground.scale_alpha(0.72)))
            );
            assert_eq!(pane.border.color, Color::TRANSPARENT);
            assert_eq!(pane.border.width, 0.0);
            assert_eq!(pane.border.radius.top_left, 16.0);

            // High-opacity glass surface style & floating dock style
            let surface = glass_surface_style(p, 16.0);
            assert_eq!(surface, glass_card_style(p, 16.0));
            assert_eq!(surface.text_color, Some(p.ink));
            assert_eq!(
                surface.background,
                Some(Background::Color(if dark {
                    p.raise.scale_alpha(0.94)
                } else {
                    p.ground.scale_alpha(0.96)
                }))
            );
            assert_eq!(
                surface.border.color,
                if dark {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.08)
                } else {
                    Color::from_rgba(0.0, 0.0, 0.0, 0.06)
                }
            );
            assert_eq!(surface.border.width, 1.0);
            assert_eq!(surface.shadow.offset, Vector::new(0.0, 18.0));
            assert_eq!(surface.shadow.blur_radius, 50.0);
            assert_eq!(
                surface.shadow.color,
                Color::from_rgba(0.0, 0.0, 0.0, if dark { 0.52 } else { 0.20 })
            );

            let dock = floating_dock_style(p);
            assert_eq!(dock.border.radius.top_left, 20.0);
            assert_eq!(dock.background, surface.background);

            // Button style builders across all statuses
            let pill_on = pill_button_style(p, true);
            let pill_off = pill_button_style(p, false);
            let primary_btn = primary_button_style(p);
            let secondary_btn = secondary_button_style(p);
            let ghost = ghost_button_style(p);
            let accent_btn = accent_button_style(p);
            let danger_btn = danger_button_style(p);

            for status in [
                button::Status::Active,
                button::Status::Hovered,
                button::Status::Pressed,
                button::Status::Disabled,
            ] {
                let s_on = pill_on(&theme, status);
                let s_off = pill_off(&theme, status);
                let s_pri = primary_btn(&theme, status);
                let s_sec = secondary_btn(&theme, status);
                let s_ghost = ghost(&theme, status);
                let s_acc = accent_btn(&theme, status);
                let s_dng = danger_btn(&theme, status);

                assert_eq!(s_on.border.width, 0.0);
                assert_eq!(s_off.border.width, 0.0);
                assert_eq!(s_pri.border.width, 0.0);
                assert_eq!(s_pri.border.radius.top_left, 19.0);
                assert_eq!(s_sec.border.width, 0.0);
                assert_eq!(s_sec.border.radius.top_left, 19.0);
                assert_eq!(s_ghost.border.width, 0.0);
                assert_eq!(s_acc.border.width, 0.0);
                assert_eq!(s_dng.border.width, 0.0);

                if status == button::Status::Active {
                    assert_eq!(s_on.background, Some(Background::Color(p.ink)));
                    assert_eq!(s_on.text_color, p.well);
                    assert!(contrast_ratio(s_on.text_color, p.ink) >= 4.5);

                    assert_eq!(
                        s_off.background,
                        Some(Background::Color(p.ink.scale_alpha(0.10)))
                    );
                    assert_eq!(s_off.text_color, p.ink);

                    assert_eq!(s_pri.background, Some(Background::Color(p.ink)));
                    assert_eq!(s_pri.text_color, p.well);

                    assert_eq!(
                        s_sec.background,
                        Some(Background::Color(p.ink.scale_alpha(0.12)))
                    );
                    assert_eq!(s_sec.text_color, p.ink);

                    assert_eq!(s_ghost.background, None);
                    assert_eq!(s_ghost.text_color, p.ink2);

                    assert!(contrast_ratio(s_acc.text_color, p.accent) >= 4.5);
                    assert!(contrast_ratio(s_dng.text_color, p.danger) >= 4.5);
                }

                if status == button::Status::Hovered {
                    assert_eq!(
                        s_off.background,
                        Some(Background::Color(p.ink.scale_alpha(0.18)))
                    );
                    assert_eq!(
                        s_pri.background,
                        Some(Background::Color(p.ink.scale_alpha(0.86)))
                    );
                    assert_eq!(
                        s_sec.background,
                        Some(Background::Color(p.ink.scale_alpha(0.20)))
                    );
                    assert_eq!(
                        s_ghost.background,
                        Some(Background::Color(p.ink.scale_alpha(0.09)))
                    );
                    assert_eq!(s_ghost.text_color, p.ink);
                }
            }

            // Subtle scrollable: completely invisible at rest, 0.20 on hover, 0.38 on drag
            let scroll = subtle_scrollable_style(p);
            let active = scroll(
                &theme,
                scrollable::Status::Active {
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert!(active.vertical_rail.background.is_none());
            assert_eq!(active.vertical_rail.border.width, 0.0);
            assert_eq!(
                active.vertical_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );
            assert_eq!(active.vertical_rail.scroller.border.width, 0.0);

            let hovered = scroll(
                &theme,
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert!(hovered.vertical_rail.background.is_none());
            assert_eq!(
                hovered.vertical_rail.scroller.background,
                Background::Color(p.ink.scale_alpha(0.20))
            );
            assert_eq!(
                hovered.horizontal_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );

            let dragged = scroll(
                &theme,
                scrollable::Status::Dragged {
                    is_horizontal_scrollbar_dragged: false,
                    is_vertical_scrollbar_dragged: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert!(dragged.vertical_rail.background.is_none());
            assert_eq!(
                dragged.vertical_rail.scroller.background,
                Background::Color(p.ink.scale_alpha(0.38))
            );

            // Hidden scrollable: always transparent in every status
            let hidden = hidden_scrollable_style(p);
            for status in [
                scrollable::Status::Active {
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: true,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
                scrollable::Status::Dragged {
                    is_horizontal_scrollbar_dragged: true,
                    is_vertical_scrollbar_dragged: true,
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
            ] {
                let s = hidden(&theme, status);
                assert!(s.vertical_rail.background.is_none());
                assert!(s.horizontal_rail.background.is_none());
                assert_eq!(
                    s.vertical_rail.scroller.background,
                    Background::Color(Color::TRANSPARENT)
                );
                assert_eq!(
                    s.horizontal_rail.scroller.background,
                    Background::Color(Color::TRANSPARENT)
                );
            }
        }
    }
}

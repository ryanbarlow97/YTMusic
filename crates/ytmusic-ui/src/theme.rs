//! Clean-room OKLCH adaptive color engine, artwork seed extractor, and
//! Dark/Light glass surface palette for `ytmusic-ui`.
//!
//! All color synthesis happens in the perceptually uniform OKLCH space
//! (Björn Ottosson's OKLab polar representation) with binary-search sRGB
//! gamut clipping so hue stays stable across lightness shifts, and WCAG 2.1
//! relative-luminance contrast checks enforce legible foreground/background
//! pairings across the entire 360° hue wheel.

use iced::widget::{button, container, scrollable};
use iced::{Background, Border, Color, Shadow, Theme, Vector};
use ytmusic_core::AppearanceScheme;

/// Primary geometric grotesque UI typeface (`Mona Sans`).
pub const MONA_SANS: iced::Font = iced::Font::with_name("Mona Sans");

/// Regular weight (`400`) Mona Sans font.
pub const FONT_REGULAR: iced::Font = MONA_SANS;

/// Medium weight (`500`) Mona Sans font.
pub const FONT_MEDIUM: iced::Font = iced::Font {
    weight: iced::font::Weight::Medium,
    ..MONA_SANS
};

/// Semibold weight (`600`) Mona Sans font.
pub const FONT_SEMIBOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::Semibold,
    ..MONA_SANS
};

/// Bold weight (`700`) Mona Sans font.
pub const FONT_BOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::Bold,
    ..MONA_SANS
};

/// ExtraBold weight (`800`) Mona Sans font.
pub const FONT_EXTRABOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::ExtraBold,
    ..MONA_SANS
};

/// Chromatic seed extracted from track artwork (or the default neutral obsidian + warm coral seed).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seed {
    /// OKLCH hue angle in degrees in `[0.0, 360.0)`.
    pub hue: f32,
    /// OKLCH chroma representing perceptual saturation.
    pub chroma: f32,
    /// Whether the source artwork carried strong chromatic presence.
    pub vivid: bool,
}

impl Seed {
    /// Neutral obsidian ground paired with a warm coral accent (`18°`) shown
    /// when no artwork has played yet or dynamic artwork tinting is disabled.
    pub const DEFAULT: Self = Self {
        hue: 18.0,
        chroma: 0.0,
        vivid: false,
    };

    /// Smoothly interpolates between `self` and `target` at factor `t` in `[0.0, 1.0]`,
    /// taking the shortest angular arc around the 360° hue circle.
    #[must_use]
    pub fn lerp(self, target: Self, t: f32) -> Self {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let start_hue = wrap_hue(self.hue);
        let delta = shortest_hue_delta(start_hue, wrap_hue(target.hue));
        let hue = wrap_hue(start_hue + delta * t);
        let chroma = self.chroma + (target.chroma - self.chroma) * t;
        let vivid = if t < 0.5 { self.vivid } else { target.vivid };

        Self { hue, chroma, vivid }
    }
}

impl Default for Seed {
    fn default() -> Self {
        Self::DEFAULT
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
    /// Builds a full WCAG-verified Dark or Light palette from a chromatic `Seed`.
    #[must_use]
    pub fn build(seed: Seed, dark: bool) -> Self {
        let h = wrap_hue(seed.hue);
        let chroma = if seed.chroma.is_finite() {
            seed.chroma.max(0.0)
        } else {
            0.0
        };
        let clean_seed = Seed {
            hue: h,
            chroma,
            vivid: seed.vivid,
        };
        let grey = chroma < 0.012;

        // Whisper-subtle surface chroma so the room stays deep obsidian (or crisp
        // light paper) and album covers remain the brightest objects on screen.
        let c = if grey {
            0.0
        } else {
            (chroma * 0.12).clamp(0.006, 0.016)
        };

        let ah = h;
        let h_warm = wrap_hue(h + 32.0);
        let h_cool = wrap_hue(h - 32.0);

        // Neutral default seeds pair an obsidian/paper ground with warm coral accent chroma.
        let raw_accent_c = if grey { 0.17 } else { chroma };

        // Yellows need additional lightness lift so they stay luminous instead of muddy.
        let yellow_lift = 0.10 * (ah - 110.0).to_radians().cos().max(0.0);

        if dark {
            let well = oklch_to_color(0.115, c * 0.8, h, 1.0);
            let ground = oklch_to_color(0.165, c, h, 1.0);
            let surface = oklch_to_color(0.20, c * 1.05, h, 1.0);
            let raise = oklch_to_color(0.235, c * 1.1, h, 1.0);
            let raise2 = oklch_to_color(0.300, c * 1.2, h, 1.0);
            let glass = ground.scale_alpha(0.78);
            let border = Color::from_rgba(1.0, 1.0, 1.0, 0.06);
            let border_strong = Color::from_rgba(1.0, 1.0, 1.0, 0.12);

            let ink = oklch_to_color(0.985, c * 0.2, h, 1.0);
            let ink2 = oklch_to_color(0.77, c, h, 1.0);
            let ink3 = oklch_to_color(0.65, c, h, 1.0);

            let accent_c = raw_accent_c.clamp(0.13, 0.20);
            let (accent, accent_l, on_accent) =
                tune_dark_accent(0.76 + yellow_lift, accent_c, ah, ground);
            let accent_hover = oklch_to_color((accent_l + 0.06).min(0.92), accent_c, ah, 1.0);

            let danger = Color::from_rgb8(0xff, 0x7a, 0x68);
            let success = oklch_to_color(0.75, 0.16, 152.0, 1.0);

            let glow_c = if grey {
                0.0
            } else {
                (chroma * 1.25).clamp(0.09, 0.19)
            };
            let glow = [
                oklch_to_color(0.46, glow_c, h, 1.0),
                oklch_to_color(0.42, glow_c * 0.85, h_warm, 1.0),
                oklch_to_color(0.38, glow_c * 0.75, h_cool, 1.0),
            ];

            Self {
                dark: true,
                seed: clean_seed,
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
            // Light mode: crisp frosted paper surfaces with high glass opacity so
            // ambient artwork washes never compromise text legibility.
            let well = oklch_to_color(0.915, c * 1.4, h, 1.0);
            let ground = oklch_to_color(0.982, c * 0.5, h, 1.0);
            let surface = oklch_to_color(0.96, c * 0.8, h, 1.0);
            let raise = oklch_to_color(0.94, c, h, 1.0);
            let raise2 = oklch_to_color(0.895, c * 1.3, h, 1.0);
            let glass = ground.scale_alpha(0.86);
            let border = Color::from_rgba(0.0, 0.0, 0.0, 0.06);
            let border_strong = Color::from_rgba(0.0, 0.0, 0.0, 0.12);

            let ink = oklch_to_color(0.19, c, h, 1.0);
            let ink2 = oklch_to_color(0.40, c, h, 1.0);
            let ink3 = oklch_to_color(0.475, c, h, 1.0);

            let accent_c = raw_accent_c.clamp(0.12, 0.20);
            let (accent, accent_l, on_accent) = tune_light_accent(0.50, accent_c, ah, ground);
            let accent_hover = oklch_to_color((accent_l - 0.06).max(0.28), accent_c, ah, 1.0);

            let danger = Color::from_rgb8(0xc6, 0x36, 0x26);
            let success = oklch_to_color(0.48, 0.14, 152.0, 1.0);

            let glow_c = if grey { 0.0 } else { chroma.clamp(0.08, 0.15) };
            let glow = [
                oklch_to_color(0.78, glow_c, h, 1.0),
                oklch_to_color(0.82, glow_c * 0.85, h_warm, 1.0),
                oklch_to_color(0.75, glow_c * 0.75, h_cool, 1.0),
            ];

            Self {
                dark: false,
                seed: clean_seed,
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

/// Extracts an artwork-tinted `Seed` from raw RGBA8 pixel data.
///
/// Samples across the image (striding large frames for sub-millisecond cost),
/// skips near-black, near-white, neutral, and transparent/border pixels,
/// weights pixels by `chroma^1.6 * mid_lightness_weight`, and computes the
/// circular-mean hue and clamped chroma of the strongest chromatic neighborhood.
/// Falls back to [`Seed::DEFAULT`] when the image is flat grey, monochrome, or empty.
#[must_use]
pub fn seed_from_rgba(rgba: &[u8], width: u32, height: u32) -> Seed {
    if width == 0 || height == 0 || rgba.len() < 4 {
        return Seed::DEFAULT;
    }

    let w = width as usize;
    let h = height as usize;
    let available_pixels = rgba.len() / 4;
    if available_pixels < w {
        return Seed::DEFAULT;
    }
    let effective_h = h.min(available_pixels / w);
    if effective_h == 0 {
        return Seed::DEFAULT;
    }

    // Trim narrow outer borders on non-tiny images to ignore letterbox frames and rounded edges.
    let margin_x = if w >= 16 { w / 16 } else { 0 };
    let margin_y = if effective_h >= 16 {
        effective_h / 16
    } else {
        0
    };
    let x_start = margin_x;
    let x_end = w.saturating_sub(margin_x).max(x_start + 1);
    let y_start = margin_y;
    let y_end = effective_h.saturating_sub(margin_y).max(y_start + 1);

    let span_x = x_end - x_start;
    let span_y = y_end - y_start;
    let step_x = (span_x / 48).max(1);
    let step_y = (span_y / 48).max(1);

    const BINS: usize = 24;
    #[derive(Clone, Copy, Default)]
    struct HueBin {
        weight: f32,
        sin_sum: f32,
        cos_sum: f32,
        chroma_sum: f32,
    }

    let mut bins = [HueBin::default(); BINS];
    let mut valid_samples: u32 = 0;
    let mut chromatic_samples: u32 = 0;

    let mut y = y_start;
    while y < y_end {
        let row_offset = y * w;
        let mut x = x_start;
        while x < x_end {
            let idx = (row_offset + x) * 4;
            let a = rgba[idx + 3];
            if a >= 180 {
                valid_samples += 1;
                let r = f32::from(rgba[idx]) / 255.0;
                let g = f32::from(rgba[idx + 1]) / 255.0;
                let b = f32::from(rgba[idx + 2]) / 255.0;
                let (l, c, hue) = srgb_to_oklch(r, g, b);

                // Ignore near-black, near-white, and achromatic pixels whose hue is noise.
                if c >= 0.035 && (0.14..=0.94).contains(&l) {
                    chromatic_samples += 1;
                    let dist = ((l - 0.56) / 0.42).clamp(-1.0, 1.0);
                    let mid_lightness_weight = (1.0 - dist * dist).max(0.12);
                    let weight = c.powf(1.6) * mid_lightness_weight;

                    let bin_idx = ((hue / 360.0) * BINS as f32).floor() as usize % BINS;
                    let rad = hue.to_radians();
                    let bin = &mut bins[bin_idx];
                    bin.weight += weight;
                    bin.sin_sum += weight * rad.sin();
                    bin.cos_sum += weight * rad.cos();
                    bin.chroma_sum += weight * c;
                }
            }
            x += step_x;
        }
        y += step_y;
    }

    if valid_samples == 0 || chromatic_samples == 0 {
        return Seed::DEFAULT;
    }

    let chromatic_share = chromatic_samples as f32 / valid_samples as f32;
    if chromatic_share < 0.03 {
        return Seed::DEFAULT;
    }

    // Locate the dominant 45° chromatic neighborhood (peak bin +/- 1 neighbor, wrapping mod BINS)
    // so opposing secondary accents on a cover do not cancel the primary hue into grey.
    let mut best_bin = 0usize;
    let mut best_window_weight = 0.0_f32;
    for center in 0..BINS {
        let prev = (center + BINS - 1) % BINS;
        let next = (center + 1) % BINS;
        let window_weight = bins[prev].weight + bins[center].weight + bins[next].weight;
        if window_weight > best_window_weight {
            best_window_weight = window_weight;
            best_bin = center;
        }
    }

    if best_window_weight < 1e-5 {
        return Seed::DEFAULT;
    }

    let prev = (best_bin + BINS - 1) % BINS;
    let next = (best_bin + 1) % BINS;

    let mut total_w = 0.0_f32;
    let mut total_sin = 0.0_f32;
    let mut total_cos = 0.0_f32;
    let mut total_chroma = 0.0_f32;

    for idx in [prev, best_bin, next] {
        let b = bins[idx];
        total_w += b.weight;
        total_sin += b.sin_sum;
        total_cos += b.cos_sum;
        total_chroma += b.chroma_sum;
    }

    if total_w < 1e-5 || (total_sin.abs() < 1e-7 && total_cos.abs() < 1e-7) {
        return Seed::DEFAULT;
    }

    let mean_hue = wrap_hue(total_sin.atan2(total_cos).to_degrees());
    let mean_chroma = total_chroma / total_w;

    // Gently damp chroma on mostly monochrome sleeves with only a small colored detail.
    let coverage_scale = (chromatic_share / 0.14).clamp(0.35, 1.0);
    let clamped_chroma = (mean_chroma * coverage_scale).clamp(0.04, 0.22);
    let vivid = clamped_chroma >= 0.085 && chromatic_share >= 0.08;

    Seed {
        hue: mean_hue,
        chroma: clamped_chroma,
        vivid,
    }
}

/// Decodes encoded image bytes (PNG, JPEG, WebP), downsizes to a max 48×48
/// thumbnail for sub-millisecond analysis, and extracts a [`Seed`].
#[must_use]
pub fn seed_from_image_bytes(bytes: &[u8]) -> Option<Seed> {
    let img = image::load_from_memory(bytes).ok()?;
    let thumb = if img.width() > 48 || img.height() > 48 {
        img.thumbnail(48, 48)
    } else {
        img
    };
    let rgba = thumb.to_rgba8();
    Some(seed_from_rgba(rgba.as_raw(), rgba.width(), rgba.height()))
}

/// Converts OKLCH `(l, c, h_deg)` and `alpha` into an in-gamut sRGB `iced::Color`.
///
/// Out-of-gamut colors are mapped back into sRGB via binary search along chroma
/// while holding perceptual lightness `l` and hue `h_deg` constant.
#[must_use]
pub fn oklch_to_color(l: f32, c: f32, h_deg: f32, alpha: f32) -> Color {
    let l = if l.is_finite() {
        l.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let c = if c.is_finite() { c.max(0.0) } else { 0.0 };
    let h = if h_deg.is_finite() {
        wrap_hue(h_deg)
    } else {
        0.0
    };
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

    let (mut r, mut g, mut b) = oklch_to_linear_rgb(l, c, h);
    if !in_srgb_gamut(r, g, b) {
        let mut lo = 0.0_f32;
        let mut hi = c;
        for _ in 0..20 {
            let mid = 0.5 * (lo + hi);
            let (mr, mg, mb) = oklch_to_linear_rgb(l, mid, h);
            if in_srgb_gamut(mr, mg, mb) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (r, g, b) = oklch_to_linear_rgb(l, lo, h);
    }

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

/// Computes the WCAG 2.1 relative-luminance contrast ratio in `[1.0, 21.0]`.
#[must_use]
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Translucent glass pane style with a `16px` radius, `p.ground` scaled by
/// `opacity`, and a whisper-thin `1px` `p.border` rim.
#[must_use]
pub fn pane_style(p: Palette, opacity: f32) -> container::Style {
    let alpha = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.ground.scale_alpha(alpha))),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 16.0.into(),
        },
        ..container::Style::default()
    }
}

/// Frosted glass container card style with a whisper-thin `1px` rim and soft floating shadow.
#[must_use]
pub fn glass_card_style(p: Palette, radius: f32) -> container::Style {
    let bg_alpha = if p.dark { 0.82 } else { 0.88 };
    let clean_radius = if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    };
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.45 } else { 0.16 }),
        offset: Vector::new(0.0, 12.0),
        blur_radius: 36.0,
    };

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.ground.scale_alpha(bg_alpha))),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: clean_radius.into(),
        },
        shadow,
        ..container::Style::default()
    }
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

/// Borderless inverted primary pill button (`p.ink` fill with `p.well` text).
pub fn primary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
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

/// Borderless translucent secondary pill button (`p.ink @ 12%` fill, `20%` hover, `p.ink` text).
pub fn secondary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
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

/// Borderless transparent icon/text button with a soft `p.ink @ 9%` wash on hover.
pub fn ghost_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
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

/// Borderless artwork-tinted call-to-action button with guaranteed `on_accent` contrast.
pub fn accent_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.35 } else { 0.16 }),
        offset: Vector::new(0.0, 6.0),
        blur_radius: 18.0,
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
                    blur_radius: 10.0,
                    offset: Vector::new(0.0, 3.0),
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
            radius: 10.0.into(),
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

/// Subtle, floating rounded pill scrollbar (`6px` radius) with a transparent rail
/// and a soft thumb at `p.ink @ 0.22` (`0.38` on hover).
pub fn subtle_scrollable_style(
    p: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let rest_thumb = p.ink.scale_alpha(0.22);
    let hover_thumb = p.ink.scale_alpha(0.38);
    let drag_thumb = p.ink.scale_alpha(0.52);

    let make_rail = |thumb_color: Color, disabled: bool| scrollable::Rail {
        background: None,
        border: Border::default(),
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
            scrollable::Status::Active {
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(rest_thumb, is_vertical_scrollbar_disabled),
                make_rail(rest_thumb, is_horizontal_scrollbar_disabled),
            ),
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered,
                is_vertical_scrollbar_hovered,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    if is_vertical_scrollbar_hovered {
                        hover_thumb
                    } else {
                        rest_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_hovered {
                        hover_thumb
                    } else {
                        rest_thumb
                    },
                    is_horizontal_scrollbar_disabled,
                ),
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
                        rest_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_dragged {
                        drag_thumb
                    } else {
                        rest_thumb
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

// ---------------------------------------------------------------------------
// Internal color-space & contrast helpers
// ---------------------------------------------------------------------------

const MIN_WCAG_AA_TARGET: f32 = 4.6;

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

fn srgb_to_linear(u: f32) -> f32 {
    let u = if u.is_finite() {
        u.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if u <= 0.04045 {
        u / 12.92
    } else {
        ((u + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(u: f32) -> f32 {
    let u = if u.is_finite() {
        u.clamp(0.0, 1.0)
    } else {
        0.0
    };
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
    const EPS: f32 = 1e-4;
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

/// Tunes a dark-mode accent lightness upward if necessary so both `(accent, ground)`
/// and `(on_accent, accent)` comfortably exceed WCAG AA (4.5:1), preferring
/// `oklch(0.14, 0.03, hue)` for `on_accent`.
fn tune_dark_accent(initial_l: f32, chroma: f32, hue: f32, ground: Color) -> (Color, f32, Color) {
    let preferred_on_accent = oklch_to_color(0.14, 0.03, hue, 1.0);
    let mut l = initial_l.clamp(0.65, 0.92);
    for _ in 0..16 {
        let candidate = oklch_to_color(l, chroma, hue, 1.0);
        let on_accent = if contrast_ratio(preferred_on_accent, candidate) >= MIN_WCAG_AA_TARGET {
            preferred_on_accent
        } else {
            pick_on_accent(candidate, hue)
        };
        if contrast_ratio(candidate, ground) >= MIN_WCAG_AA_TARGET
            && contrast_ratio(on_accent, candidate) >= MIN_WCAG_AA_TARGET
        {
            return (candidate, l, on_accent);
        }
        l = (l + 0.02).min(0.94);
    }
    let final_color = oklch_to_color(l, chroma, hue, 1.0);
    let on_accent = if contrast_ratio(preferred_on_accent, final_color) >= MIN_WCAG_AA_TARGET {
        preferred_on_accent
    } else {
        pick_on_accent(final_color, hue)
    };
    (final_color, l, on_accent)
}

/// Tunes a light-mode accent lightness downward if necessary so both `(accent, ground)`
/// and `(on_accent, accent)` comfortably exceed WCAG AA (4.5:1), preferring
/// `oklch(0.99, 0.0, hue)` for `on_accent`.
fn tune_light_accent(initial_l: f32, chroma: f32, hue: f32, ground: Color) -> (Color, f32, Color) {
    let preferred_on_accent = oklch_to_color(0.99, 0.0, hue, 1.0);
    let mut l = initial_l.clamp(0.32, 0.56);
    for _ in 0..16 {
        let candidate = oklch_to_color(l, chroma, hue, 1.0);
        let on_accent = if contrast_ratio(preferred_on_accent, candidate) >= MIN_WCAG_AA_TARGET {
            preferred_on_accent
        } else {
            pick_on_accent(candidate, hue)
        };
        if contrast_ratio(candidate, ground) >= MIN_WCAG_AA_TARGET
            && contrast_ratio(on_accent, candidate) >= MIN_WCAG_AA_TARGET
        {
            return (candidate, l, on_accent);
        }
        l = (l - 0.02).max(0.24);
    }
    let final_color = oklch_to_color(l, chroma, hue, 1.0);
    let on_accent = if contrast_ratio(preferred_on_accent, final_color) >= MIN_WCAG_AA_TARGET {
        preferred_on_accent
    } else {
        pick_on_accent(final_color, hue)
    };
    (final_color, l, on_accent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn solid_rgba(r: u8, g: u8, b: u8, a: u8, width: u32, height: u32) -> Vec<u8> {
        let count = (width as usize) * (height as usize);
        let mut buf = Vec::with_capacity(count * 4);
        for _ in 0..count {
            buf.extend_from_slice(&[r, g, b, a]);
        }
        buf
    }

    fn angular_distance(a: f32, b: f32) -> f32 {
        shortest_hue_delta(wrap_hue(a), wrap_hue(b)).abs()
    }

    #[test]
    fn wcag_contrast_passes_around_full_hue_wheel_dark_and_light() {
        for step in 0..12 {
            let hue = (step as f32) * 30.0;
            for &chroma in &[0.0_f32, 0.04_f32, 0.14_f32, 0.22_f32] {
                let seed = Seed {
                    hue,
                    chroma,
                    vivid: chroma >= 0.09,
                };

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
                            p.glass.a >= 0.84,
                            "light glass alpha {:.2} must be >= 0.84",
                            p.glass.a
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn seed_from_rgba_recovers_warm_red_blue_and_emerald() {
        // Warm red
        let red_buf = solid_rgba(220, 52, 40, 255, 32, 32);
        let (_, _, expected_red_h) = srgb_to_oklch(220.0 / 255.0, 52.0 / 255.0, 40.0 / 255.0);
        let red_seed = seed_from_rgba(&red_buf, 32, 32);
        assert!(red_seed.vivid, "warm red should be vivid");
        assert!(
            angular_distance(red_seed.hue, expected_red_h) < 3.0,
            "red hue {:.1} differed from expected {:.1}",
            red_seed.hue,
            expected_red_h
        );

        // Vivid blue
        let blue_buf = solid_rgba(32, 98, 232, 255, 32, 32);
        let (_, _, expected_blue_h) = srgb_to_oklch(32.0 / 255.0, 98.0 / 255.0, 232.0 / 255.0);
        let blue_seed = seed_from_rgba(&blue_buf, 32, 32);
        assert!(blue_seed.vivid, "vivid blue should be vivid");
        assert!(
            angular_distance(blue_seed.hue, expected_blue_h) < 3.0,
            "blue hue {:.1} differed from expected {:.1}",
            blue_seed.hue,
            expected_blue_h
        );

        // Emerald green
        let emerald_buf = solid_rgba(18, 174, 112, 255, 32, 32);
        let (_, _, expected_emerald_h) = srgb_to_oklch(18.0 / 255.0, 174.0 / 255.0, 112.0 / 255.0);
        let emerald_seed = seed_from_rgba(&emerald_buf, 32, 32);
        assert!(emerald_seed.vivid, "emerald should be vivid");
        assert!(
            angular_distance(emerald_seed.hue, expected_emerald_h) < 3.0,
            "emerald hue {:.1} differed from expected {:.1}",
            emerald_seed.hue,
            expected_emerald_h
        );
    }

    #[test]
    fn seed_from_rgba_falls_back_to_default_on_grey_black_white_or_empty() {
        let grey = solid_rgba(128, 128, 128, 255, 24, 24);
        assert_eq!(seed_from_rgba(&grey, 24, 24), Seed::DEFAULT);

        let black = solid_rgba(8, 8, 8, 255, 24, 24);
        assert_eq!(seed_from_rgba(&black, 24, 24), Seed::DEFAULT);

        let white = solid_rgba(252, 252, 252, 255, 24, 24);
        assert_eq!(seed_from_rgba(&white, 24, 24), Seed::DEFAULT);

        let transparent = solid_rgba(240, 20, 20, 0, 16, 16);
        assert_eq!(seed_from_rgba(&transparent, 16, 16), Seed::DEFAULT);

        assert_eq!(seed_from_rgba(&[], 0, 0), Seed::DEFAULT);
    }

    #[test]
    fn seed_lerp_uses_shortest_arc_across_zero_boundary() {
        let from = Seed {
            hue: 350.0,
            chroma: 0.10,
            vivid: true,
        };
        let to = Seed {
            hue: 10.0,
            chroma: 0.20,
            vivid: true,
        };

        let mid = from.lerp(to, 0.5);
        assert!(
            angular_distance(mid.hue, 0.0) < 0.01,
            "expected midpoint near 0°, got {:.2}° (must not wrap through 180°)",
            mid.hue
        );
        assert!((mid.chroma - 0.15).abs() < 1e-5);

        let quarter = from.lerp(to, 0.25);
        assert!(
            angular_distance(quarter.hue, 355.0) < 0.01,
            "expected 355°, got {:.2}°",
            quarter.hue
        );

        let reverse_mid = to.lerp(from, 0.5);
        assert!(
            angular_distance(reverse_mid.hue, 0.0) < 0.01,
            "reverse lerp expected midpoint near 0°, got {:.2}°",
            reverse_mid.hue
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
    fn seed_from_image_bytes_decodes_and_downscales_png() {
        let mut img = image::RgbaImage::new(96, 96);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([28, 164, 118, 255]);
        }
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("encode png");

        let seed = seed_from_image_bytes(&bytes).expect("decode emerald png");
        let (_, _, expected_h) = srgb_to_oklch(28.0 / 255.0, 164.0 / 255.0, 118.0 / 255.0);
        assert!(seed.vivid);
        assert!(angular_distance(seed.hue, expected_h) < 3.0);
        assert!(seed_from_image_bytes(b"not an image").is_none());
    }

    #[test]
    fn scheme_resolution_and_forced_dark_behave_correctly() {
        let vivid_blue = Seed {
            hue: 255.0,
            chroma: 0.19,
            vivid: true,
        };

        let forced = Palette::forced_dark(vivid_blue);
        assert!(forced.dark);

        let sys_light = Palette::from_scheme(vivid_blue, AppearanceScheme::System, false, true);
        assert!(!sys_light.dark);
        assert_eq!(sys_light.seed.hue, 255.0);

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
    fn seed_from_rgba_ignores_black_and_transparent_borders() {
        let (w, h) = (48_u32, 48_u32);
        let mut rgba = vec![0_u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let border = x < 8 || x >= w - 8 || y < 8 || y >= h - 8;
                if border {
                    // Alternating transparent and near-black border pixels
                    if (x + y) % 2 == 0 {
                        rgba[idx..idx + 4].copy_from_slice(&[255, 220, 0, 0]);
                    } else {
                        rgba[idx..idx + 4].copy_from_slice(&[6, 6, 6, 255]);
                    }
                } else {
                    // Deep indigo core
                    rgba[idx..idx + 4].copy_from_slice(&[72, 64, 214, 255]);
                }
            }
        }

        let (_, _, expected_h) = srgb_to_oklch(72.0 / 255.0, 64.0 / 255.0, 214.0 / 255.0);
        let seed = seed_from_rgba(&rgba, w, h);
        assert!(seed.vivid);
        assert!(
            angular_distance(seed.hue, expected_h) < 3.0,
            "indigo hue {:.1} differed from expected {:.1}",
            seed.hue,
            expected_h
        );
    }

    #[test]
    fn default_seed_tokens_and_mona_sans_fonts_match_spec() {
        assert_eq!(
            Seed::DEFAULT,
            Seed {
                hue: 18.0,
                chroma: 0.0,
                vivid: false,
            }
        );

        let dark = Palette::build(Seed::DEFAULT, true);
        assert!((dark.well.r - dark.well.g).abs() < 1e-5);
        assert!((dark.ground.r - dark.ground.b).abs() < 1e-5);
        assert_eq!(dark.glass, dark.ground.scale_alpha(0.78));
        assert_eq!(dark.border, Color::from_rgba(1.0, 1.0, 1.0, 0.06));
        assert_eq!(dark.border_strong, Color::from_rgba(1.0, 1.0, 1.0, 0.12));
        assert_eq!(dark.danger, Color::from_rgb8(0xff, 0x7a, 0x68));
        let (_, acc_c, acc_h) = srgb_to_oklch(dark.accent.r, dark.accent.g, dark.accent.b);
        assert!(acc_c >= 0.13, "default dark accent should be warm coral");
        assert!(angular_distance(acc_h, 18.0) < 2.0);
        assert!(contrast_ratio(dark.on_accent, dark.accent) >= 4.5);

        let light = Palette::build(Seed::DEFAULT, false);
        assert!((light.ground.r - light.ground.b).abs() < 1e-5);
        assert_eq!(light.glass, light.ground.scale_alpha(0.86));
        assert_eq!(light.border, Color::from_rgba(0.0, 0.0, 0.0, 0.06));
        assert_eq!(light.border_strong, Color::from_rgba(0.0, 0.0, 0.0, 0.12));
        assert_eq!(light.danger, Color::from_rgb8(0xc6, 0x36, 0x26));
        assert!(contrast_ratio(light.accent, light.ground) >= 4.5);
        assert!(contrast_ratio(light.on_accent, light.accent) >= 4.5);

        assert_eq!(MONA_SANS.family, iced::font::Family::Name("Mona Sans"));
        assert_eq!(FONT_REGULAR, MONA_SANS);
        assert_eq!(FONT_MEDIUM.weight, iced::font::Weight::Medium);
        assert_eq!(FONT_SEMIBOLD.weight, iced::font::Weight::Semibold);
        assert_eq!(FONT_BOLD.weight, iced::font::Weight::Bold);
        assert_eq!(FONT_EXTRABOLD.weight, iced::font::Weight::ExtraBold);
    }

    #[test]
    fn glow_triad_and_style_builders_work_in_dark_and_light_modes() {
        let seed = Seed {
            hue: 210.0,
            chroma: 0.16,
            vivid: true,
        };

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

            // Pane style
            let pane = pane_style(p, 0.78);
            assert_eq!(pane.text_color, Some(p.ink));
            assert_eq!(
                pane.background,
                Some(Background::Color(p.ground.scale_alpha(0.78)))
            );
            assert_eq!(pane.border.color, p.border);
            assert_eq!(pane.border.width, 1.0);
            assert_eq!(pane.border.radius.top_left, 16.0);

            // Glass card style
            let card = glass_card_style(p, 16.0);
            assert_eq!(card.text_color, Some(p.ink));
            assert_eq!(
                card.background,
                Some(Background::Color(p.ground.scale_alpha(if dark {
                    0.82
                } else {
                    0.88
                })))
            );
            assert_eq!(card.border.color, p.border);
            assert_eq!(card.border.width, 1.0);
            assert_eq!(card.shadow.offset, Vector::new(0.0, 12.0));
            assert_eq!(card.shadow.blur_radius, 36.0);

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
                assert_eq!(s_sec.border.width, 0.0);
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

            // Scrollable style builder across statuses
            let scroll = subtle_scrollable_style(p);
            let active = scroll(
                &theme,
                scrollable::Status::Active {
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert!(active.vertical_rail.background.is_none());
            assert_eq!(
                active.vertical_rail.scroller.background,
                Background::Color(p.ink.scale_alpha(0.22))
            );
            let hovered = scroll(
                &theme,
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                hovered.vertical_rail.scroller.background,
                Background::Color(p.ink.scale_alpha(0.38))
            );
            let _dragged = scroll(
                &theme,
                scrollable::Status::Dragged {
                    is_horizontal_scrollbar_dragged: false,
                    is_vertical_scrollbar_dragged: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
        }
    }
}

//! Interactive GPU-accelerated `iced::widget::canvas` visual widgets for `ytmusic-ui`:
//!
//! 1. [`BarChart`] / [`bar_chart`] — Open-canvas, borderless Listening Stats bar chart with
//!    fixed-height single-line top caption (zero layout wrap jitter), right-gutter Y-axis
//!    labels, solid accent bars capped at `26px` with `4px` rounded tops, hover spotlighting
//!    that never dims non-zero bars on empty columns, and overlap-free X-axis label thinning.
//! 2. [`RecordPlayer`] / [`record_player`] — Matte dark vinyl platter (`80.8%` diameter) with
//!    concentric microgrooves, `5px` center label collar, stationary diagonal specular sheen,
//!    spindle pin, and a bilaterally mirrored 144-spoke radial accent spectrum halo.
//! 3. [`EqCurve`] / [`eq_curve`] — Borderless interactive 10-band parametric EQ spline
//!    (`32 Hz .. 16 kHz`, `-12 ..= +12 dB`) with left-button-only drag lock, `3px` Catmull-Rom
//!    curve, `20%` translucent fill to `0 dB`, `7px` circular accent handles, top-edge dB
//!    readout flip, and double-click reset to `0.0 dB`.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::marker::PhantomData;
use std::time::{Duration, Instant};

use iced::alignment;
use iced::border;
use iced::font;
use iced::mouse;
use iced::widget::{canvas, text};
use iced::window;
use iced::{Color, Element, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};
use ytmusic_audio::SpectrumFrame;
use ytmusic_core::{BarPoint, EQ_FREQUENCIES, LEVEL_BANDS, duration_text};

use crate::theme::Palette;

// ============================================================================
// Shared Color & Math Utilities
// ============================================================================

#[inline]
const fn rgb8(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_angle(rad: f32) -> f32 {
    if rad.is_finite() {
        rad.rem_euclid(TAU)
    } else {
        0.0
    }
}

#[inline]
fn with_alpha(color: Color, alpha: f32) -> Color {
    Color {
        a: sanitize_unit(alpha),
        ..color
    }
}

#[inline]
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = sanitize_unit(t);
    Color::from_rgba(
        (a.r + (b.r - a.r) * t).clamp(0.0, 1.0),
        (a.g + (b.g - a.g) * t).clamp(0.0, 1.0),
        (a.b + (b.b - a.b) * t).clamp(0.0, 1.0),
        (a.a + (b.a - a.a) * t).clamp(0.0, 1.0),
    )
}

#[inline]
fn medium_font() -> Font {
    Font {
        weight: font::Weight::Medium,
        ..Font::DEFAULT
    }
}

#[inline]
fn semibold_font() -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    }
}

fn truncate_single_line(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = input.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

// ============================================================================
// 1. BarChart — Open-Canvas Listening Stats Interactive Bar Chart
// ============================================================================

const BAR_CAPTION_HEIGHT: f32 = 24.0;
const BAR_PAD_TOP: f32 = BAR_CAPTION_HEIGHT + 12.0;
const BAR_PAD_BOTTOM: f32 = 28.0;
const BAR_RIGHT_GUTTER: f32 = 72.0;
const BAR_MAX_WIDTH: f32 = 26.0;
const BAR_TOP_RADIUS: f32 = 4.0;
const BAR_MIN_HEIGHT: f32 = 3.0;
const BAR_SIBLING_DIM_ALPHA: f32 = 0.42;

/// Interactive Listening Stats bar chart element.
///
/// Renders directly on a transparent, borderless canvas with subtle `9%` horizontal hairlines,
/// a `22%` bottom baseline hairline, right-aligned Y-axis labels in a `72px` right gutter,
/// solid accent bars capped at `26px` width with `4px` top corners, sibling dimming (`0.42`)
/// only when hovering a non-zero bar, and a fixed-height single-line top caption row.
pub fn bar_chart<'a, M: 'a>(bars: &'a [BarPoint], palette: Palette, height: f32) -> Element<'a, M> {
    let safe_height = if height.is_finite() {
        height.max(1.0)
    } else {
        180.0
    };
    canvas(BarChart::new(bars, palette))
        .width(Length::Fill)
        .height(Length::Fixed(safe_height))
        .into()
}

/// Internal hover state persisted by [`BarChart`] across redraws.
#[derive(Debug, Default)]
pub struct BarChartState {
    hovered: Option<usize>,
}

/// `iced::widget::canvas::Program` implementation for the Listening Stats bar chart.
#[derive(Debug)]
pub struct BarChart<'a> {
    bars: &'a [BarPoint],
    palette: Palette,
}

impl<'a> BarChart<'a> {
    /// Creates a new [`BarChart`] program referencing `bars` styled with `palette`.
    #[must_use]
    pub fn new(bars: &'a [BarPoint], palette: Palette) -> Self {
        Self { bars, palette }
    }
}

/// Computes `(top_secs, grid_values)` using clean rounded minute/hour intervals (1..=3 lines).
fn nice_bar_scale(max_secs: u64) -> (u64, Vec<u64>) {
    if max_secs == 0 {
        return (0, Vec::new());
    }

    const SHORT_STEPS_SECS: &[u64] = &[60, 120];
    const NICE_STEPS_SECS: &[u64] = &[
        5 * 60,
        10 * 60,
        15 * 60,
        30 * 60,
        60 * 60,
        120 * 60,
        180 * 60,
        300 * 60,
        600 * 60,
        1200 * 60,
        3000 * 60,
    ];

    let step = if max_secs <= 180 {
        SHORT_STEPS_SECS
            .iter()
            .copied()
            .find(|&s| s.saturating_mul(3) >= max_secs)
            .unwrap_or(60)
    } else if let Some(s) = NICE_STEPS_SECS
        .iter()
        .copied()
        .find(|&s| s.saturating_mul(3) >= max_secs)
    {
        s
    } else {
        let mut s = *NICE_STEPS_SECS.last().unwrap_or(&(3000 * 60));
        while s.saturating_mul(3) < max_secs {
            match s.checked_mul(2) {
                Some(next) => s = next,
                None => break,
            }
        }
        s
    };

    let count = max_secs.div_ceil(step).clamp(1, 3);
    let top = step.saturating_mul(count).max(max_secs);
    let lines = (1..=count).map(|k| step.saturating_mul(k)).collect();
    (top, lines)
}

#[derive(Debug, Clone, Copy)]
struct BarChartLayout {
    width: f32,
    plot_left: f32,
    plot_right: f32,
    plot_top: f32,
    plot_bottom: f32,
}

impl BarChartLayout {
    fn compute(size: Size) -> Option<Self> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width < 24.0
            || size.height < 48.0
        {
            return None;
        }
        let right_gutter = (size.width * 0.28).min(BAR_RIGHT_GUTTER);
        let plot_left = 0.0;
        let plot_right = size.width - right_gutter;
        let plot_top = BAR_PAD_TOP.min(size.height * 0.45);
        let plot_bottom = size.height - BAR_PAD_BOTTOM;

        if plot_right - plot_left < 8.0 || plot_bottom - plot_top < 8.0 {
            return None;
        }

        Some(Self {
            width: size.width,
            plot_left,
            plot_right,
            plot_top,
            plot_bottom,
        })
    }

    #[inline]
    fn plot_width(self) -> f32 {
        self.plot_right - self.plot_left
    }

    #[inline]
    fn plot_height(self) -> f32 {
        self.plot_bottom - self.plot_top
    }

    fn slot_width(self, count: usize) -> f32 {
        self.plot_width() / (count.max(1) as f32)
    }

    fn bar_center_x(self, index: usize, count: usize) -> f32 {
        let slot_w = self.slot_width(count);
        self.plot_left + (index as f32 + 0.5) * slot_w
    }

    fn hit_test(self, local: Point, count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        if local.x < self.plot_left
            || local.x >= self.plot_right
            || local.y < self.plot_top - 4.0
            || local.y > self.plot_bottom + BAR_PAD_BOTTOM
        {
            return None;
        }
        let slot_w = self.slot_width(count);
        let idx = ((local.x - self.plot_left) / slot_w).floor() as usize;
        Some(idx.min(count - 1))
    }

    /// Chooses non-overlapping X-axis label indices, always preserving the first and last
    /// columns when space permits so dense 30-day charts remain crisp and legible.
    fn x_label_indices(self, bars: &[BarPoint]) -> Vec<usize> {
        let count = bars.len();
        if count == 0 {
            return Vec::new();
        }
        if count == 1 {
            return vec![0];
        }

        let max_chars = bars
            .iter()
            .map(|b| b.label.chars().count())
            .max()
            .unwrap_or(1)
            .max(1);
        let slot_w = self.slot_width(count);
        let min_label_pitch = (max_chars as f32 * 7.0 + 14.0).max(40.0);
        let step = (min_label_pitch / slot_w.max(1.0)).ceil().max(1.0) as usize;

        let last = count - 1;
        let mut indices = Vec::with_capacity((count / step) + 2);
        let mut i = 0;
        while i < last {
            let remaining_px = (last - i) as f32 * slot_w;
            if i == 0 || remaining_px >= min_label_pitch {
                indices.push(i);
            }
            i += step;
        }

        if (last as f32) * slot_w >= min_label_pitch * 0.85 {
            indices.push(last);
        }

        indices
    }
}

impl<M> canvas::Program<M> for BarChart<'_> {
    type State = BarChartState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        match event {
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let next_hovered = cursor.position_in(bounds).and_then(|local| {
                    BarChartLayout::compute(bounds.size())
                        .and_then(|layout| layout.hit_test(local, self.bars.len()))
                });

                if next_hovered != state.hovered {
                    state.hovered = next_hovered;
                    return Some(canvas::Action::request_redraw());
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorLeft) if state.hovered.is_some() => {
                state.hovered = None;
                return Some(canvas::Action::request_redraw());
            }
            _ => {}
        }

        None
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let p = self.palette;

        let Some(layout) = BarChartLayout::compute(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        let hovered = state.hovered.filter(|&idx| idx < self.bars.len());
        let max_secs = self.bars.iter().map(|b| b.seconds).max().unwrap_or(0);
        let total_secs: u64 = self.bars.iter().map(|b| b.seconds).sum();
        let (top_secs, grid_values) = nice_bar_scale(max_secs);

        // 1. Clean single-line caption above the plot (fixed height -> zero layout jitter).
        let caption_y = BAR_CAPTION_HEIGHT * 0.5;
        let max_caption_chars = (((layout.width - 4.0) / 7.2).floor() as usize).max(12);

        let (caption_text, caption_color, caption_font, caption_size) = match hovered {
            Some(idx) => {
                let bar = &self.bars[idx];
                let heading = if bar.tooltip.trim().is_empty() {
                    bar.label.trim()
                } else {
                    bar.tooltip.trim()
                };
                let dur = duration_text(bar.seconds);
                let full = if heading.is_empty() {
                    dur
                } else {
                    format!("{heading}  ·  {dur}")
                };
                let color = if bar.seconds > 0 { p.ink } else { p.ink2 };
                (
                    truncate_single_line(&full, max_caption_chars),
                    color,
                    semibold_font(),
                    Pixels(12.5),
                )
            }
            None => {
                let full = if self.bars.is_empty() || total_secs == 0 {
                    "No listening activity in this period".to_string()
                } else {
                    format!(
                        "Hover a bar for details  ·  {} total",
                        duration_text(total_secs)
                    )
                };
                (
                    truncate_single_line(&full, max_caption_chars),
                    p.ink3,
                    Font::DEFAULT,
                    Pixels(12.0),
                )
            }
        };

        frame.fill_text(canvas::Text {
            content: caption_text,
            position: Point::new(layout.plot_left, caption_y),
            max_width: layout.width.max(24.0),
            color: caption_color,
            size: caption_size,
            font: caption_font,
            align_x: text::Alignment::Left,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Auto,
            ..canvas::Text::default()
        });

        // 2. Subtle 9% ink horizontal hairlines + right-aligned Y-axis labels in the 72px gutter.
        let grid_stroke = canvas::Stroke::default()
            .with_color(with_alpha(p.ink, 0.09))
            .with_width(1.0);
        let right_gutter_max_w = (layout.width - layout.plot_right - 8.0).max(20.0);

        for val_secs in grid_values {
            let frac = (val_secs as f32 / top_secs.max(1) as f32).clamp(0.0, 1.0);
            let y = layout.plot_bottom - frac * layout.plot_height();

            frame.stroke(
                &canvas::Path::line(
                    Point::new(layout.plot_left, y),
                    Point::new(layout.plot_right, y),
                ),
                grid_stroke,
            );

            frame.fill_text(canvas::Text {
                content: duration_text(val_secs),
                position: Point::new(layout.width, y),
                max_width: right_gutter_max_w,
                color: p.ink3,
                size: Pixels(11.5),
                font: Font::DEFAULT,
                align_x: text::Alignment::Right,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        // Bottom X-axis hairline ONLY (22% ink).
        frame.stroke(
            &canvas::Path::line(
                Point::new(layout.plot_left, layout.plot_bottom),
                Point::new(layout.plot_right, layout.plot_bottom),
            ),
            canvas::Stroke::default()
                .with_color(with_alpha(p.ink, 0.22))
                .with_width(1.0),
        );

        if self.bars.is_empty() {
            return vec![frame.into_geometry()];
        }

        // 3. Crisp solid accent bars capped at 26px width with 4px top radius & flat bottom.
        // CRITICAL: hovering a 0-second column must NEVER dim non-zero bars!
        let hovered_has_value =
            hovered.is_some_and(|idx| self.bars.get(idx).is_some_and(|b| b.seconds > 0));

        let count = self.bars.len();
        let slot_w = layout.slot_width(count);
        let bar_w = (slot_w - 2.0).clamp(1.5, BAR_MAX_WIDTH).min(slot_w);
        let plot_h = layout.plot_height();

        for (i, bar) in self.bars.iter().enumerate() {
            if bar.seconds == 0 {
                continue;
            }

            let is_hovered = hovered == Some(i);
            let slot_x = layout.plot_left + i as f32 * slot_w;
            let bar_x = slot_x + (slot_w - bar_w) * 0.5;

            let ratio = (bar.seconds as f32 / top_secs.max(1) as f32).clamp(0.0, 1.0);
            let bar_h = (ratio * plot_h).clamp(BAR_MIN_HEIGHT, plot_h);
            let bar_top = layout.plot_bottom - bar_h;
            let top_r = BAR_TOP_RADIUS.min(bar_w * 0.5).min(bar_h * 0.5);

            let bar_path = canvas::Path::rounded_rectangle(
                Point::new(bar_x, bar_top),
                Size::new(bar_w, bar_h),
                border::Radius {
                    top_left: top_r,
                    top_right: top_r,
                    bottom_right: 0.0,
                    bottom_left: 0.0,
                },
            );

            let fill_color = if hovered_has_value && !is_hovered {
                with_alpha(p.accent, BAR_SIBLING_DIM_ALPHA)
            } else {
                p.accent
            };
            frame.fill(&bar_path, fill_color);
        }

        // 4. Intelligently thinned X-axis labels (first flush-left, rest centered with guard).
        let label_y = layout.plot_bottom + 14.0;
        let label_indices = layout.x_label_indices(self.bars);

        for idx in label_indices {
            let label = self.bars[idx].label.trim();
            if label.is_empty() {
                continue;
            }
            let cx = layout.bar_center_x(idx, count);
            let est_half_w = label.chars().count() as f32 * 3.6;

            let (pos_x, align_x) = if idx == 0 {
                (layout.plot_left, text::Alignment::Left)
            } else if cx + est_half_w > layout.plot_right + 16.0 {
                (layout.plot_right, text::Alignment::Right)
            } else if cx - est_half_w < layout.plot_left {
                (layout.plot_left, text::Alignment::Left)
            } else {
                (cx, text::Alignment::Center)
            };

            let is_hovered = hovered == Some(idx);
            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(pos_x, label_y),
                max_width: 96.0,
                color: if is_hovered { p.ink } else { p.ink3 },
                size: Pixels(11.5),
                font: if is_hovered {
                    medium_font()
                } else {
                    Font::DEFAULT
                },
                align_x,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

// ============================================================================
// 2. RecordPlayer — Matte Vinyl Platter + 144-Spoke Mirrored Accent Halo
// ============================================================================

const RECORD_SPOKES: usize = 144;
const RECORD_PLATTER_RADIUS_FRAC: f32 = 0.404; // 80.8% diameter
const RECORD_INNER_RING_FRAC: f32 = 0.418; // 1.4% tight breathing gap outside platter
const RECORD_REACH_FRAC: f32 = 0.068; // max outward bloom reach
const RECORD_SPOKE_WIDTH_FRAC: f32 = 0.0062;
const RECORD_REST_DOT_LEN: f32 = 1.2;
const RECORD_SPOKE_EXPONENT: f32 = 1.7;
const RECORD_REST_ALPHA: f32 = 0.42;
const RECORD_PEAK_ALPHA: f32 = 0.92;
const RECORD_LABEL_DIAMETER_FRAC: f32 = 0.47;
const RECORD_COLLAR_PX: f32 = 5.0;
const RECORD_GROOVE_PITCH: f32 = 4.0;

const VINYL_BASE: Color = rgb8(0x14, 0x12, 0x12);
const VINYL_GROOVE_RIDGE: Color = rgb8(0x1f, 0x1c, 0x1c);
const VINYL_GROOVE_TROUGH: Color = rgb8(0x12, 0x10, 0x10);
const LABEL_COLLAR: Color = rgb8(0x0c, 0x0a, 0x0a);
const SPINDLE_CORE: Color = rgb8(0x0a, 0x09, 0x09);

/// Configuration and live audio telemetry for [`record_player`].
#[derive(Debug, Clone)]
pub struct RecordPlayerProps {
    pub spectrum: SpectrumFrame,
    pub playing: bool,
    pub angle_rad: f32,
    pub palette: Palette,
    pub size: f32,
}

/// Matte dark vinyl platter surrounded by a restrained, bilaterally mirrored 144-spoke
/// radial accent spectrum halo.
///
/// Layers cleanly behind circular center cover artwork in Stage / Now Playing while
/// remaining visually complete standalone with concentric microgrooves, `5px` center
/// label collar, stationary diagonal specular sheen wedges, and a crisp spindle pin.
pub fn record_player<'a, M: 'a>(props: RecordPlayerProps) -> Element<'a, M> {
    let side = if props.size.is_finite() {
        props.size.max(1.0)
    } else {
        240.0
    };
    canvas(RecordPlayer::new(props))
        .width(Length::Fixed(side))
        .height(Length::Fixed(side))
        .into()
}

/// `iced::widget::canvas::Program` implementation for [`record_player`].
#[derive(Debug, Clone)]
pub struct RecordPlayer {
    props: RecordPlayerProps,
}

impl RecordPlayer {
    /// Creates a new [`RecordPlayer`] canvas program.
    #[must_use]
    pub fn new(props: RecordPlayerProps) -> Self {
        Self { props }
    }
}

/// Builds a closed annular wedge path spanning `[start_angle, end_angle]` between
/// `inner_radius` and `outer_radius`, avoiding multi-arc `move_to` sub-path breaks.
fn annular_wedge_path(
    center: Point,
    inner_radius: f32,
    outer_radius: f32,
    start_angle: f32,
    end_angle: f32,
    steps: usize,
) -> canvas::Path {
    let steps = steps.max(4);
    let sweep = end_angle - start_angle;
    canvas::Path::new(|b| {
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let a = start_angle + sweep * t;
            let (sin_a, cos_a) = a.sin_cos();
            let pt = Point::new(
                center.x + outer_radius * cos_a,
                center.y + outer_radius * sin_a,
            );
            if i == 0 {
                b.move_to(pt);
            } else {
                b.line_to(pt);
            }
        }
        for i in (0..=steps).rev() {
            let t = i as f32 / steps as f32;
            let a = start_angle + sweep * t;
            let (sin_a, cos_a) = a.sin_cos();
            let pt = Point::new(
                center.x + inner_radius * cos_a,
                center.y + inner_radius * sin_a,
            );
            b.line_to(pt);
        }
        b.close();
    })
}

/// Draws a soft feathered stationary specular sheen lobe spanning `[start_rad, end_rad]`,
/// peaking smoothly at `peak_rad` with exact combined peak opacity `peak_alpha`.
#[allow(clippy::too_many_arguments)]
fn draw_specular_sheen_lobe(
    frame: &mut canvas::Frame,
    center: Point,
    inner_r: f32,
    outer_r: f32,
    start_rad: f32,
    peak_rad: f32,
    end_rad: f32,
    peak_alpha: f32,
) {
    const LAYERS: usize = 8;
    let peak = peak_alpha.clamp(0.0, 0.95);
    let layer_alpha = 1.0 - (1.0 - peak).powf(1.0 / LAYERS as f32);
    let color = Color::from_rgba(1.0, 1.0, 1.0, layer_alpha);

    for layer in 0..LAYERS {
        let t = (layer as f32 + 0.5) / LAYERS as f32;
        let shrink = 1.0 - t * t * 0.86;
        let a0 = peak_rad - (peak_rad - start_rad) * shrink;
        let a1 = peak_rad + (end_rad - peak_rad) * shrink;
        let wedge = annular_wedge_path(center, inner_r, outer_r, a0, a1, 14);
        frame.fill(&wedge, color);
    }
}

/// Converts a clockwise conic angle stop (`0.0..=1.0`, starting from `24°` clockwise of 12 o'clock)
/// into standard canvas radians (`0` = 3 o'clock, `+PI/2` = 6 o'clock).
#[inline]
fn sheen_conic_rad(turn_frac: f32) -> f32 {
    (-90.0_f32 + 24.0 + turn_frac * 360.0).to_radians()
}

/// Linearly interpolates the 48 log-FFT `bands` onto 72 half-circle samples mirrored
/// bilaterally around the vertical axis across all 144 spokes (bass at 6 o'clock, treble
/// at 12 o'clock).
fn spoke_band_level(bands: &[f32; LEVEL_BANDS], spoke: usize, spoke_count: usize) -> f32 {
    let count = spoke_count.max(1) as f32;
    let share = ((spoke as f32 / count) * 2.0 - 1.0).abs();
    let place = (1.0 - share) * (LEVEL_BANDS - 1) as f32;
    let lo = (place.floor() as usize).min(LEVEL_BANDS - 1);
    let hi = (lo + 1).min(LEVEL_BANDS - 1);
    let frac = (place - lo as f32).clamp(0.0, 1.0);

    let v0 = sanitize_unit(bands[lo]);
    let v1 = sanitize_unit(bands[hi]);
    (v0 + (v1 - v0) * frac).clamp(0.0, 1.0)
}

impl<M> canvas::Program<M> for RecordPlayer {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        if !side.is_finite() || side < 16.0 {
            return vec![frame.into_geometry()];
        }

        let p = self.props.palette;
        let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
        let r_max = side * 0.5;
        let platter_r = (side * RECORD_PLATTER_RADIUS_FRAC).max(8.0);
        let label_r = (platter_r * RECORD_LABEL_DIAMETER_FRAC).max(4.0);
        let collar_w = RECORD_COLLAR_PX.min((platter_r - label_r) * 0.25).max(1.5);
        let collar_outer_r = label_r + collar_w;

        // 1. Soft floating platter drop shadow beneath the vinyl disc.
        let shadow_offset_y = (side * 0.022).clamp(3.0, 16.0);
        let max_spread = (side * 0.052).min((r_max - platter_r - 1.0).max(0.0));
        if max_spread > 0.5 {
            const SHADOW_STEPS: usize = 5;
            for step in (0..SHADOW_STEPS).rev() {
                let t = (step + 1) as f32 / SHADOW_STEPS as f32;
                let sr = platter_r + max_spread * t;
                let sy = (center.y + shadow_offset_y * t)
                    .min(bounds.height - sr - 0.5)
                    .max(center.y);
                let alpha = if p.dark {
                    0.11 * (1.0 - t * 0.65)
                } else {
                    0.07 * (1.0 - t * 0.65)
                };
                frame.fill(
                    &canvas::Path::circle(Point::new(center.x, sy), sr),
                    Color::from_rgba(0.0, 0.0, 0.0, alpha),
                );
            }
        }

        // 2. 144 ultra-fine bilaterally mirrored rounded `--accent` radial spokes.
        //    Start at 41.8% radius (1.4% tight breathing gap outside the 40.4% platter),
        //    expanding gently up to 6.8% reach with a nonlinear `level^1.7` curve.
        let inner_r = side * RECORD_INNER_RING_FRAC;
        let reach = side * RECORD_REACH_FRAC;
        let line_width = (side * RECORD_SPOKE_WIDTH_FRAC).max(2.0);
        let max_tip_r = (r_max - line_width * 0.5 - 0.5).max(inner_r + RECORD_REST_DOT_LEN);

        for spoke in 0..RECORD_SPOKES {
            let level = if self.props.playing {
                spoke_band_level(&self.props.spectrum.bands, spoke, RECORD_SPOKES)
            } else {
                0.0
            };
            let shaped = level.powf(RECORD_SPOKE_EXPONENT);
            let far_r = (inner_r + RECORD_REST_DOT_LEN + reach * shaped).min(max_tip_r);

            // Spoke 0 starts at 6 o'clock (+PI/2): bass blooms at bottom, treble at top.
            let theta = FRAC_PI_2 + (spoke as f32 / RECORD_SPOKES as f32) * TAU;
            let (sin_t, cos_t) = theta.sin_cos();

            let p0 = Point::new(center.x + inner_r * cos_t, center.y + inner_r * sin_t);
            let p1 = Point::new(center.x + far_r * cos_t, center.y + far_r * sin_t);

            let alpha = RECORD_REST_ALPHA + (RECORD_PEAK_ALPHA - RECORD_REST_ALPHA) * shaped;
            frame.stroke(
                &canvas::Path::line(p0, p1),
                canvas::Stroke::default()
                    .with_color(with_alpha(p.accent, alpha))
                    .with_width(line_width)
                    .with_line_cap(canvas::LineCap::Round),
            );
        }

        // 3. Deep dark matte vinyl platter (`#141212`) + fine concentric microgrooves.
        frame.fill(&canvas::Path::circle(center, platter_r), VINYL_BASE);

        let groove_start = collar_outer_r + 1.5;
        let groove_end = platter_r - 1.5;
        if groove_end > groove_start + 2.0 {
            let groove_span = groove_end - groove_start;
            let pitch = RECORD_GROOVE_PITCH.max(groove_span / 68.0);
            let mut r = groove_start;
            while r < groove_end {
                let ridge_r = r + pitch * 0.55;
                if ridge_r < groove_end {
                    frame.stroke(
                        &canvas::Path::circle(center, ridge_r),
                        canvas::Stroke::default()
                            .with_color(VINYL_GROOVE_RIDGE)
                            .with_width(0.85),
                    );
                }
                let trough_r = r + pitch * 0.88;
                if trough_r < groove_end {
                    frame.stroke(
                        &canvas::Path::circle(center, trough_r),
                        canvas::Stroke::default()
                            .with_color(VINYL_GROOVE_TROUGH)
                            .with_width(0.95),
                    );
                }
                r += pitch;
            }
        }

        // Subtle outer lead-in rim glint (`rgb(255 255 255 / 0.09)`).
        frame.stroke(
            &canvas::Path::circle(center, (platter_r * 0.987).max(1.0)),
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.09))
                .with_width(1.0),
        );

        // 4. Soft stationary diagonal specular sheen wedges across the groove band
        //    (masked off the center label & collar).
        let sheen_inner = collar_outer_r.max(platter_r * 0.481);
        let sheen_outer = platter_r - 0.5;
        if sheen_outer > sheen_inner + 2.0 {
            draw_specular_sheen_lobe(
                &mut frame,
                center,
                sheen_inner,
                sheen_outer,
                sheen_conic_rad(0.05),
                sheen_conic_rad(0.10),
                sheen_conic_rad(0.16),
                0.17,
            );
            draw_specular_sheen_lobe(
                &mut frame,
                center,
                sheen_inner,
                sheen_outer,
                sheen_conic_rad(0.49),
                sheen_conic_rad(0.57),
                sheen_conic_rad(0.64),
                0.13,
            );
        }

        // 5. Subtle 5px `#0c0a0a` center label collar around the 47% center artwork area.
        frame.fill(&canvas::Path::circle(center, collar_outer_r), LABEL_COLLAR);

        let label_bg = lerp_color(VINYL_GROOVE_RIDGE, p.accent, 0.12);
        frame.fill(&canvas::Path::circle(center, label_r), label_bg);

        if label_r > 12.0 {
            frame.stroke(
                &canvas::Path::circle(center, label_r * 0.86),
                canvas::Stroke::default()
                    .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))
                    .with_width(0.8),
            );
            let angle = sanitize_angle(self.props.angle_rad);
            let marker_r = label_r * 0.68;
            let (sin_a, cos_a) = angle.sin_cos();
            let marker_pt = Point::new(center.x + marker_r * cos_a, center.y + marker_r * sin_a);
            frame.fill(
                &canvas::Path::circle(marker_pt, (platter_r * 0.015).clamp(1.5, 2.8)),
                with_alpha(p.accent, 0.50),
            );
        }

        // 6. Center spindle pin (`2.2%` of platter, `#0a0909` with `2px` `22%` white ring).
        let pin_r = (platter_r * 0.022).clamp(2.0, 6.0).min(label_r * 0.4);
        frame.fill(&canvas::Path::circle(center, pin_r), SPINDLE_CORE);
        frame.stroke(
            &canvas::Path::circle(center, pin_r + 1.0),
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.22))
                .with_width(2.0),
        );

        vec![frame.into_geometry()]
    }
}

// ============================================================================
// 3. EqCurve — Borderless Interactive 10-Band Parametric EQ Spline Canvas
// ============================================================================

const EQ_BANDS: usize = 10;
const EQ_MIN_DB: f32 = -12.0;
const EQ_MAX_DB: f32 = 12.0;
const EQ_CANVAS_HEIGHT: f32 = 192.0;
const EQ_FLIP_THRESHOLD_DB: f32 = 8.0;
const EQ_DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);
const EQ_DOUBLE_CLICK_MAX_DIST: f32 = 10.0;
const EQ_HANDLE_RADIUS: f32 = 7.0;
const EQ_HANDLE_DIRECT_HIT_RADIUS: f32 = 8.5;

/// Visual and DSP parameters for [`eq_curve`].
#[derive(Debug, Clone)]
pub struct EqCurveProps {
    /// 10-band gain values in `-12.0 ..= +12.0` dB (`32 Hz .. 16 kHz`).
    pub gains: [f32; 10],
    /// Whether the equalizer is active (dimmed & non-interactive when `false`).
    pub enabled: bool,
    pub palette: Palette,
}

/// Interactive 10-band parametric EQ spline canvas (`32 Hz .. 16 kHz`, `-12 ..= +12 dB`).
///
/// - Dragging is restricted to the primary left mouse button (`mouse::Button::Left`).
/// - Tracks `dragging_band` in canvas state so dragging vertically outside the band column
///   or outside the canvas bounds keeps the band & floating dB readout locked smoothly until
///   release.
/// - Flips the floating dB readout below the handle when `gain > 8.0 dB` so it never clips
///   off the top edge.
/// - Double-clicking a band resets it cleanly to `0.0 dB` and commits on release.
/// - Dimmed and completely non-interactive when `!props.enabled`.
pub fn eq_curve<'a, M: Clone + 'a>(
    props: EqCurveProps,
    on_band_change: impl Fn(usize, f32) -> M + 'a,
    on_band_commit: impl Fn() -> M + 'a,
) -> Element<'a, M> {
    canvas(EqCurve::new(props, on_band_change, on_band_commit))
        .width(Length::Fill)
        .height(Length::Fixed(EQ_CANVAS_HEIGHT))
        .into()
}

#[derive(Debug, Clone, Copy)]
struct LastBandClick {
    band: usize,
    at: Instant,
    pos: Point,
}

/// Internal interaction state persisted by [`EqCurve`] across frames.
#[derive(Debug, Default)]
pub struct EqCurveState {
    hovered_band: Option<usize>,
    dragging_band: Option<usize>,
    drag_gain: Option<f32>,
    drag_changed: bool,
    pending_reset_commit: bool,
    last_click: Option<LastBandClick>,
}

/// `iced::widget::canvas::Program` implementation for the 10-band parametric EQ spline.
pub struct EqCurve<M, FChange, FCommit> {
    props: EqCurveProps,
    on_band_change: FChange,
    on_band_commit: FCommit,
    _message: PhantomData<fn() -> M>,
}

impl<M, FChange, FCommit> EqCurve<M, FChange, FCommit> {
    /// Creates a new [`EqCurve`] canvas program.
    #[must_use]
    pub fn new(props: EqCurveProps, on_band_change: FChange, on_band_commit: FCommit) -> Self {
        Self {
            props,
            on_band_change,
            on_band_commit,
            _message: PhantomData,
        }
    }
}

#[inline]
fn clamp_eq_gain(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    let rounded = (db.clamp(EQ_MIN_DB, EQ_MAX_DB) * 10.0).round() / 10.0;
    if rounded.abs() < 0.05 { 0.0 } else { rounded }
}

fn format_eq_freq(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{}k", (hz / 1000.0).round() as u32)
    } else {
        format!("{}", hz.round() as u32)
    }
}

fn format_db_readout(gain: f32) -> String {
    let g = clamp_eq_gain(gain);
    if g > 0.05 {
        format!("+{g:.1} dB")
    } else if g < -0.05 {
        format!("{g:.1} dB")
    } else {
        "0.0 dB".to_string()
    }
}

#[derive(Debug, Clone, Copy)]
struct EqLayout {
    width: f32,
    height: f32,
    plot_left: f32,
    plot_right: f32,
    plot_top: f32,
    plot_bottom: f32,
    first_band_x: f32,
    last_band_x: f32,
}

impl EqLayout {
    fn compute(size: Size) -> Option<Self> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width < 80.0
            || size.height < 64.0
        {
            return None;
        }
        let pad_left = 34.0_f32.min(size.width * 0.18);
        let pad_right = 14.0_f32.min(size.width * 0.08);
        let pad_top = 18.0_f32.min(size.height * 0.18);
        let pad_bottom = 26.0_f32.min(size.height * 0.24);

        let plot_left = pad_left;
        let plot_right = size.width - pad_right;
        let plot_top = pad_top;
        let plot_bottom = size.height - pad_bottom;

        if plot_right - plot_left < 36.0 || plot_bottom - plot_top < 24.0 {
            return None;
        }

        let inner_inset = ((plot_right - plot_left) * 0.03).clamp(8.0, 14.0);
        let first_band_x = plot_left + inner_inset;
        let last_band_x = plot_right - inner_inset;

        Some(Self {
            width: size.width,
            height: size.height,
            plot_left,
            plot_right,
            plot_top,
            plot_bottom,
            first_band_x,
            last_band_x,
        })
    }

    #[inline]
    fn plot_height(self) -> f32 {
        self.plot_bottom - self.plot_top
    }

    #[inline]
    fn band_x(self, index: usize) -> f32 {
        let frac = index.min(EQ_BANDS - 1) as f32 / (EQ_BANDS - 1) as f32;
        self.first_band_x + frac * (self.last_band_x - self.first_band_x)
    }

    #[inline]
    fn band_step_x(self) -> f32 {
        (self.last_band_x - self.first_band_x) / (EQ_BANDS - 1) as f32
    }

    #[inline]
    fn y_for_gain(self, gain_db: f32) -> f32 {
        let g = clamp_eq_gain(gain_db);
        let t = (EQ_MAX_DB - g) / (EQ_MAX_DB - EQ_MIN_DB);
        self.plot_top + t * self.plot_height()
    }

    #[inline]
    fn gain_for_y(self, y: f32) -> f32 {
        let t = ((y - self.plot_top) / self.plot_height()).clamp(0.0, 1.0);
        clamp_eq_gain(EQ_MAX_DB - t * (EQ_MAX_DB - EQ_MIN_DB))
    }

    #[inline]
    fn node_point(self, index: usize, gain_db: f32) -> Point {
        Point::new(self.band_x(index), self.y_for_gain(gain_db))
    }

    /// Resolves which EQ band column or handle a local cursor coordinate targets.
    fn hit_test_band(self, local: Point, gains: &[f32; EQ_BANDS]) -> Option<usize> {
        let col_half = self.band_step_x() * 0.5;
        if local.x < self.first_band_x - col_half
            || local.x > self.last_band_x + col_half
            || local.y < self.plot_top - 14.0
            || local.y > self.plot_bottom + 14.0
        {
            return None;
        }

        // Prefer a direct hit on a node handle first.
        let mut best_handle: Option<(usize, f32)> = None;
        for (i, &gain) in gains.iter().enumerate() {
            let dist = local.distance(self.node_point(i, gain));
            if dist <= 16.0 && best_handle.is_none_or(|(_, best)| dist < best) {
                best_handle = Some((i, dist));
            }
        }
        if let Some((idx, _)) = best_handle {
            return Some(idx);
        }

        // Otherwise select the nearest band column across the plot area.
        let step = self.band_step_x().max(1.0);
        let raw = ((local.x - self.first_band_x) / step).round();
        Some(raw.clamp(0.0, (EQ_BANDS - 1) as f32) as usize)
    }

    /// Computes the pill rectangle `(top_left, size)` for a band's floating dB readout,
    /// flipping below the handle whenever `gain > 8.0 dB` so it never clips off the top edge.
    fn readout_pill_rect(self, node: Point, gain: f32) -> (Point, Size) {
        let pill_w = 56.0;
        let pill_h = 20.0;
        let gap = 13.0;

        let pill_left = (node.x - pill_w * 0.5).clamp(4.0, (self.width - pill_w - 4.0).max(4.0));
        let raw_top = if gain > EQ_FLIP_THRESHOLD_DB {
            node.y + gap
        } else {
            node.y - gap - pill_h
        };
        let pill_top = raw_top.clamp(2.0, (self.height - pill_h - 2.0).max(2.0));

        (Point::new(pill_left, pill_top), Size::new(pill_w, pill_h))
    }
}

#[derive(Debug, Clone, Copy)]
struct CubicSegment {
    from: Point,
    c1: Point,
    c2: Point,
    to: Point,
}

impl CubicSegment {
    #[inline]
    fn sample(self, t: f32) -> Point {
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        let w0 = u2 * u;
        let w1 = 3.0 * u2 * t;
        let w2 = 3.0 * u * t2;
        let w3 = t2 * t;
        Point::new(
            w0 * self.from.x + w1 * self.c1.x + w2 * self.c2.x + w3 * self.to.x,
            w0 * self.from.y + w1 * self.c1.y + w2 * self.c2.y + w3 * self.to.y,
        )
    }
}

/// Converts the 10 EQ control points into C1-smooth Catmull-Rom cubic Bézier segments with
/// control points clamped inside `[plot_top, plot_bottom]` to prevent ±12 dB overshoot.
fn catmull_rom_segments(
    pts: &[Point; EQ_BANDS],
    step_x: f32,
    plot_top: f32,
    plot_bottom: f32,
) -> [CubicSegment; EQ_BANDS - 1] {
    std::array::from_fn(|i| {
        let p0 = if i == 0 {
            Point::new(pts[0].x - step_x, pts[0].y)
        } else {
            pts[i - 1]
        };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < EQ_BANDS {
            pts[i + 2]
        } else {
            Point::new(pts[EQ_BANDS - 1].x + step_x, pts[EQ_BANDS - 1].y)
        };

        let c1 = Point::new(
            p1.x + (p2.x - p0.x) / 6.0,
            (p1.y + (p2.y - p0.y) / 6.0).clamp(plot_top, plot_bottom),
        );
        let c2 = Point::new(
            p2.x - (p3.x - p1.x) / 6.0,
            (p2.y - (p3.y - p1.y) / 6.0).clamp(plot_top, plot_bottom),
        );

        CubicSegment {
            from: p1,
            c1,
            c2,
            to: p2,
        }
    })
}

/// Samples the Catmull-Rom spline and splits it at every `0 dB` crossing into strictly simple
/// (non-self-intersecting) closed polygons bounded by the curve and the `y_zero` line.
fn build_zero_bounded_fill_lobes(
    segments: &[CubicSegment; EQ_BANDS - 1],
    y_zero: f32,
) -> Vec<canvas::Path> {
    const SAMPLES_PER_SEG: usize = 12;

    let mut samples = Vec::with_capacity((EQ_BANDS - 1) * SAMPLES_PER_SEG + 1);
    samples.push(segments[0].from);
    for seg in segments {
        for s in 1..=SAMPLES_PER_SEG {
            let t = s as f32 / SAMPLES_PER_SEG as f32;
            samples.push(seg.sample(t));
        }
    }

    let mut lobes = Vec::new();
    let mut current: Vec<Point> = Vec::new();

    let flush_lobe = |pts: &mut Vec<Point>, out: &mut Vec<canvas::Path>| {
        if pts.len() >= 2 {
            let has_area = pts.iter().any(|pt| (pt.y - y_zero).abs() > 0.35);
            if has_area {
                let first_x = pts[0].x;
                let last_x = pts[pts.len() - 1].x;
                let path = canvas::Path::new(|b| {
                    b.move_to(Point::new(first_x, y_zero));
                    for &pt in pts.iter() {
                        b.line_to(pt);
                    }
                    b.line_to(Point::new(last_x, y_zero));
                    b.close();
                });
                out.push(path);
            }
        }
        pts.clear();
    };

    current.push(samples[0]);
    for pair in samples.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let da = a.y - y_zero;
        let db = b.y - y_zero;

        if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
            let denom = da - db;
            let frac = if denom.abs() > 1e-6 {
                (da / denom).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let cross = Point::new(a.x + (b.x - a.x) * frac, y_zero);
            current.push(cross);
            flush_lobe(&mut current, &mut lobes);
            current.push(cross);
        }

        current.push(b);
    }
    flush_lobe(&mut current, &mut lobes);

    lobes
}

impl<M, FChange, FCommit> canvas::Program<M> for EqCurve<M, FChange, FCommit>
where
    M: Clone,
    FChange: Fn(usize, f32) -> M,
    FCommit: Fn() -> M,
{
    type State = EqCurveState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        // Completely non-interactive when EQ is disabled; clear any stale state cleanly.
        if !self.props.enabled {
            let had_state = state.hovered_band.is_some()
                || state.dragging_band.is_some()
                || state.drag_gain.is_some()
                || state.pending_reset_commit
                || state.last_click.is_some();
            if had_state {
                *state = EqCurveState::default();
                return Some(canvas::Action::request_redraw());
            }
            return None;
        }

        let layout = EqLayout::compute(bounds.size())?;

        match event {
            // ONLY primary left mouse button activates band dragging or double-click reset.
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let local = cursor.position_in(bounds)?;
                let band = layout.hit_test_band(local, &self.props.gains)?;
                let now = Instant::now();

                let is_double_click = state.last_click.is_some_and(|prev| {
                    prev.band == band
                        && now.saturating_duration_since(prev.at) <= EQ_DOUBLE_CLICK_WINDOW
                        && prev.pos.distance(local) <= EQ_DOUBLE_CLICK_MAX_DIST
                });

                if is_double_click {
                    state.last_click = None;
                    state.dragging_band = None;
                    state.drag_gain = None;
                    state.drag_changed = false;
                    state.pending_reset_commit = true;
                    state.hovered_band = Some(band);
                    return Some(
                        canvas::Action::publish((self.on_band_change)(band, 0.0)).and_capture(),
                    );
                }

                state.last_click = Some(LastBandClick {
                    band,
                    at: now,
                    pos: local,
                });
                state.pending_reset_commit = false;
                state.dragging_band = Some(band);
                state.hovered_band = Some(band);

                let current_gain = clamp_eq_gain(self.props.gains[band]);
                let node = layout.node_point(band, current_gain);

                // Clicking directly on the handle grabs it without sudden gain jump;
                // clicking elsewhere in the band column jumps smoothly to the pointer.
                if local.distance(node) <= EQ_HANDLE_DIRECT_HIT_RADIUS {
                    state.drag_gain = Some(current_gain);
                    state.drag_changed = false;
                    return Some(canvas::Action::request_redraw().and_capture());
                }

                let new_gain = layout.gain_for_y(local.y);
                state.drag_gain = Some(new_gain);
                state.drag_changed = (new_gain - current_gain).abs() > 1e-4;
                if state.drag_changed {
                    return Some(
                        canvas::Action::publish((self.on_band_change)(band, new_gain))
                            .and_capture(),
                    );
                }
                return Some(canvas::Action::request_redraw().and_capture());
            }

            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                // While waiting for finger-up after a double-click reset, keep 0.0 dB locked.
                if state.pending_reset_commit {
                    return Some(canvas::Action::capture());
                }

                // Active drag: stay locked to `dragging_band` even outside its column or bounds!
                if let Some(band) = state.dragging_band {
                    let Some(local) = cursor.position_from(bounds.position()) else {
                        return Some(canvas::Action::capture());
                    };
                    let new_gain = layout.gain_for_y(local.y);
                    let prev_gain = state
                        .drag_gain
                        .unwrap_or_else(|| clamp_eq_gain(self.props.gains[band]));

                    state.drag_gain = Some(new_gain);
                    if (new_gain - prev_gain).abs() > 1e-4 {
                        state.drag_changed = true;
                        return Some(
                            canvas::Action::publish((self.on_band_change)(band, new_gain))
                                .and_capture(),
                        );
                    }
                    return Some(canvas::Action::capture());
                }

                // Passive hover update.
                let next_hover = cursor
                    .position_in(bounds)
                    .and_then(|local| layout.hit_test_band(local, &self.props.gains));
                if next_hover != state.hovered_band {
                    state.hovered_band = next_hover;
                    return Some(canvas::Action::request_redraw());
                }
            }

            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let next_hover = cursor
                    .position_in(bounds)
                    .and_then(|local| layout.hit_test_band(local, &self.props.gains));

                if state.pending_reset_commit {
                    state.pending_reset_commit = false;
                    state.hovered_band = next_hover;
                    return Some(canvas::Action::publish((self.on_band_commit)()).and_capture());
                }

                if state.dragging_band.is_some() {
                    let should_commit = state.drag_changed;
                    state.dragging_band = None;
                    state.drag_gain = None;
                    state.drag_changed = false;
                    state.hovered_band = next_hover;

                    if should_commit {
                        return Some(
                            canvas::Action::publish((self.on_band_commit)()).and_capture(),
                        );
                    }
                    return Some(canvas::Action::request_redraw().and_capture());
                }
            }

            canvas::Event::Mouse(mouse::Event::CursorLeft) => {
                if state.dragging_band.is_none() && state.hovered_band.is_some() {
                    state.hovered_band = None;
                    return Some(canvas::Action::request_redraw());
                }
            }

            canvas::Event::Window(window::Event::Unfocused)
                if state.dragging_band.is_some() || state.pending_reset_commit =>
            {
                let should_commit = state.drag_changed || state.pending_reset_commit;
                state.dragging_band = None;
                state.drag_gain = None;
                state.drag_changed = false;
                state.pending_reset_commit = false;
                state.hovered_band = None;
                if should_commit {
                    return Some(canvas::Action::publish((self.on_band_commit)()));
                }
                return Some(canvas::Action::request_redraw());
            }

            _ => {}
        }

        None
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !self.props.enabled {
            return mouse::Interaction::None;
        }
        if state.dragging_band.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let hovering = cursor.position_in(bounds).is_some_and(|local| {
            EqLayout::compute(bounds.size())
                .and_then(|layout| layout.hit_test_band(local, &self.props.gains))
                .is_some()
        });
        if hovering {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let Some(layout) = EqLayout::compute(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        let p = self.props.palette;
        let enabled = self.props.enabled;
        let dim = if enabled { 1.0 } else { 0.45 };

        // Resolve effective gains (locking dragged band visually for zero-lag response).
        let mut gains = self.props.gains.map(clamp_eq_gain);
        if enabled
            && let Some(band) = state.dragging_band
            && band < EQ_BANDS
            && let Some(g) = state.drag_gain
        {
            gains[band] = clamp_eq_gain(g);
        }

        let active_band = if enabled {
            state.dragging_band.or(state.hovered_band)
        } else {
            None
        };
        let is_dragging = enabled && state.dragging_band.is_some();

        // 1. Ultra-subtle 9% horizontal ±12 / ±6 / 0 dB hairlines (0 dB at 18%), zero box border.
        let ref_stroke = canvas::Stroke::default()
            .with_color(with_alpha(p.ink, 0.09 * dim))
            .with_width(1.0);
        let zero_stroke = canvas::Stroke::default()
            .with_color(with_alpha(p.ink, 0.18 * dim))
            .with_width(1.0);

        for (db, label) in [
            (12.0_f32, "+12"),
            (6.0, "+6"),
            (0.0, "0"),
            (-6.0, "-6"),
            (-12.0, "-12"),
        ] {
            let y = layout.y_for_gain(db);
            let is_zero = db.abs() < f32::EPSILON;
            frame.stroke(
                &canvas::Path::line(
                    Point::new(layout.plot_left, y),
                    Point::new(layout.plot_right, y),
                ),
                if is_zero { zero_stroke } else { ref_stroke },
            );

            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(layout.plot_left - 8.0, y),
                max_width: (layout.plot_left - 2.0).max(16.0),
                color: if is_zero {
                    p.ink2.scale_alpha(dim)
                } else {
                    p.ink3.scale_alpha(0.85 * dim)
                },
                size: Pixels(10.0),
                font: Font::DEFAULT,
                align_x: text::Alignment::Right,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        // 2. Bottom frequency labels (32 .. 16k) + subtle active-band vertical guide only.
        let freq_label_y = layout.plot_bottom + 15.0;
        for (i, &hz) in EQ_FREQUENCIES.iter().enumerate() {
            let x = layout.band_x(i);
            let is_active = active_band == Some(i);

            if is_active {
                frame.stroke(
                    &canvas::Path::line(
                        Point::new(x, layout.plot_top),
                        Point::new(x, layout.plot_bottom),
                    ),
                    canvas::Stroke::default()
                        .with_color(with_alpha(p.accent, if is_dragging { 0.28 } else { 0.16 }))
                        .with_width(1.0),
                );
            }

            frame.fill_text(canvas::Text {
                content: format_eq_freq(hz),
                position: Point::new(x, freq_label_y),
                max_width: 36.0,
                color: if is_active {
                    p.ink
                } else {
                    p.ink3.scale_alpha(dim)
                },
                size: Pixels(10.5),
                font: if is_active {
                    medium_font()
                } else {
                    Font::DEFAULT
                },
                align_x: text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        // 3. Sleek 3px `--accent` Catmull-Rom curve + soft 20% `--accent` fill to 0 dB.
        let pts: [Point; EQ_BANDS] = std::array::from_fn(|i| layout.node_point(i, gains[i]));
        let segments = catmull_rom_segments(
            &pts,
            layout.band_step_x(),
            layout.plot_top,
            layout.plot_bottom,
        );
        let y_zero = layout.y_for_gain(0.0);

        let curve_color = if enabled {
            p.accent
        } else {
            with_alpha(p.ink3, 0.48)
        };
        let fill_color = if enabled {
            with_alpha(p.accent, 0.20)
        } else {
            with_alpha(p.ink3, 0.08)
        };

        for lobe in build_zero_bounded_fill_lobes(&segments, y_zero) {
            frame.fill(&lobe, fill_color);
        }

        let spline_path = canvas::Path::new(|b| {
            b.move_to(pts[0]);
            for seg in &segments {
                b.bezier_curve_to(seg.c1, seg.c2, seg.to);
            }
        });

        frame.stroke(
            &spline_path,
            canvas::Stroke::default()
                .with_color(curve_color)
                .with_width(3.0)
                .with_line_cap(canvas::LineCap::Round)
                .with_line_join(canvas::LineJoin::Round),
        );

        // 4. Crisp 7px circular `--accent` handles with subtle 2px dark/ground ring.
        for (i, &node) in pts.iter().enumerate() {
            let is_active = active_band == Some(i);
            let is_band_dragging = enabled && state.dragging_band == Some(i);

            if is_active {
                let halo_r = if is_band_dragging { 12.5 } else { 10.5 };
                frame.fill(
                    &canvas::Path::circle(node, halo_r),
                    with_alpha(p.accent, if is_band_dragging { 0.22 } else { 0.13 }),
                );
            }

            let radius = if !enabled {
                5.5
            } else if is_band_dragging {
                EQ_HANDLE_RADIUS + 0.5
            } else {
                EQ_HANDLE_RADIUS
            };

            let fill_color = if !enabled {
                with_alpha(p.ink3, 0.55)
            } else if is_active {
                p.accent_hover
            } else {
                p.accent
            };

            frame.fill(&canvas::Path::circle(node, radius), fill_color);
            frame.stroke(
                &canvas::Path::circle(node, radius),
                canvas::Stroke::default()
                    .with_color(p.ground)
                    .with_width(2.0),
            );
        }

        // 5. Borderless floating dB readout for hovered/dragged band (flips below > +8 dB).
        if let Some(band) = active_band {
            let gain = gains[band];
            let node = pts[band];
            let (pill_pos, pill_size) = layout.readout_pill_rect(node, gain);

            let pill_path =
                canvas::Path::rounded_rectangle(pill_pos, pill_size, border::Radius::new(6.0));
            let pill_bg = if p.dark {
                with_alpha(p.ground, 0.90)
            } else {
                with_alpha(p.surface, 0.95)
            };
            frame.fill(&pill_path, pill_bg);

            frame.fill_text(canvas::Text {
                content: format_db_readout(gain),
                position: Point::new(
                    pill_pos.x + pill_size.width * 0.5,
                    pill_pos.y + pill_size.height * 0.5,
                ),
                max_width: pill_size.width,
                color: p.ink,
                size: Pixels(11.0),
                font: semibold_font(),
                align_x: text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bars(count: usize) -> Vec<BarPoint> {
        (0..count)
            .map(|i| BarPoint {
                key: format!("d{i}"),
                label: format!("Dec {}", i + 1),
                tooltip: format!("December {}, 2026", i + 1),
                seconds: if i % 3 == 0 {
                    0
                } else {
                    ((i + 1) * 300) as u64
                },
            })
            .collect()
    }

    #[test]
    fn bar_chart_thins_30_labels_without_overlap() {
        let bars = sample_bars(30);
        let layout = BarChartLayout::compute(Size::new(520.0, 180.0)).expect("valid layout");
        let indices = layout.x_label_indices(&bars);

        assert!(!indices.is_empty());
        assert_eq!(*indices.first().expect("first"), 0);
        assert_eq!(*indices.last().expect("last"), 29);
        assert!(indices.len() < 30);

        for pair in indices.windows(2) {
            let x0 = layout.bar_center_x(pair[0], bars.len());
            let x1 = layout.bar_center_x(pair[1], bars.len());
            assert!(x1 - x0 >= 40.0, "labels too close: {x0} vs {x1}");
        }
    }

    #[test]
    fn bar_chart_layout_reserves_72px_right_gutter() {
        let layout = BarChartLayout::compute(Size::new(520.0, 220.0)).expect("valid layout");
        assert_eq!(layout.plot_left, 0.0);
        assert!((layout.width - layout.plot_right - BAR_RIGHT_GUTTER).abs() < 1e-4);
    }

    #[test]
    fn bar_chart_nice_scale_produces_at_most_three_steps() {
        assert_eq!(nice_bar_scale(0), (0, Vec::new()));

        let (top, lines) = nice_bar_scale(4200);
        assert_eq!(top, 5400);
        assert_eq!(lines, vec![1800, 3600, 5400]);

        for max_secs in [1_u64, 45, 180, 300, 950, 3600, 200_000, 1_000_000] {
            let (scale_top, scale_lines) = nice_bar_scale(max_secs);
            assert!(scale_top >= max_secs);
            assert!((1..=3).contains(&scale_lines.len()));
            assert_eq!(*scale_lines.last().expect("non-empty scale"), scale_top);
        }
    }

    #[test]
    fn record_player_spokes_mirror_bilaterally_with_bass_at_bottom_and_treble_at_top() {
        let bands: [f32; LEVEL_BANDS] =
            std::array::from_fn(|i| i as f32 / (LEVEL_BANDS - 1) as f32);

        let bottom = spoke_band_level(&bands, 0, RECORD_SPOKES);
        let top = spoke_band_level(&bands, RECORD_SPOKES / 2, RECORD_SPOKES);
        assert!(
            bottom.abs() < 1e-5,
            "expected bass (0.0) at bottom: {bottom}"
        );
        assert!(
            (top - 1.0).abs() < 1e-5,
            "expected treble (1.0) at top: {top}"
        );

        for k in 1..(RECORD_SPOKES / 2) {
            let left = spoke_band_level(&bands, k, RECORD_SPOKES);
            let right = spoke_band_level(&bands, RECORD_SPOKES - k, RECORD_SPOKES);
            assert!(
                (left - right).abs() < 1e-5,
                "asymmetry at spoke {k}: left={left}, right={right}"
            );
        }

        let nan_bands = [f32::NAN; LEVEL_BANDS];
        assert_eq!(spoke_band_level(&nan_bands, 12, RECORD_SPOKES), 0.0);
    }

    #[test]
    fn eq_gain_coordinate_roundtrip_and_clamp() {
        let layout = EqLayout::compute(Size::new(360.0, EQ_CANVAS_HEIGHT)).expect("valid layout");
        for db in [-12.0_f32, -6.0, 0.0, 6.0, 12.0] {
            let y = layout.y_for_gain(db);
            let recovered = layout.gain_for_y(y);
            assert!(
                (recovered - db).abs() <= 0.1,
                "db={db}, recovered={recovered}"
            );
        }
        assert_eq!(layout.gain_for_y(-200.0), 12.0);
        assert_eq!(layout.gain_for_y(900.0), -12.0);
        assert_eq!(clamp_eq_gain(f32::NAN), 0.0);
        assert_eq!(clamp_eq_gain(-0.0), 0.0);
    }

    #[test]
    fn eq_readout_flips_below_handle_above_8_db() {
        let layout = EqLayout::compute(Size::new(360.0, EQ_CANVAS_HEIGHT)).expect("valid layout");

        let high_node = layout.node_point(4, 10.5);
        let (high_pos, _) = layout.readout_pill_rect(high_node, 10.5);
        assert!(
            high_pos.y > high_node.y,
            "expected readout below node at +10.5 dB: pill_y={}, node_y={}",
            high_pos.y,
            high_node.y
        );

        let mid_node = layout.node_point(4, 4.0);
        let (mid_pos, mid_size) = layout.readout_pill_rect(mid_node, 4.0);
        assert!(
            mid_pos.y + mid_size.height < mid_node.y,
            "expected readout above node at +4.0 dB"
        );
    }

    #[test]
    fn eq_frequency_labels_match_standard_ten_bands() {
        let labels: Vec<String> = EQ_FREQUENCIES
            .iter()
            .map(|&hz| format_eq_freq(hz))
            .collect();
        assert_eq!(
            labels,
            vec![
                "32", "64", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"
            ]
        );
    }

    #[test]
    fn catmull_rom_control_points_stay_within_plot_bounds() {
        let layout = EqLayout::compute(Size::new(360.0, EQ_CANVAS_HEIGHT)).expect("valid layout");
        let gains = [-12.0, 12.0, 12.0, -12.0, -12.0, 12.0, 0.0, 12.0, -12.0, 0.0];
        let pts: [Point; EQ_BANDS] = std::array::from_fn(|i| layout.node_point(i, gains[i]));
        let segs = catmull_rom_segments(
            &pts,
            layout.band_step_x(),
            layout.plot_top,
            layout.plot_bottom,
        );
        for seg in &segs {
            assert!(seg.c1.y >= layout.plot_top && seg.c1.y <= layout.plot_bottom);
            assert!(seg.c2.y >= layout.plot_top && seg.c2.y <= layout.plot_bottom);
        }
    }
}

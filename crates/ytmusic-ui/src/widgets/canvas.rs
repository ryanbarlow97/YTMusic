//! Interactive GPU-accelerated `iced::widget::canvas` visual widgets for `ytmusic-ui`:
//!
//! 1. [`BarChart`] / [`bar_chart`] — Listening Stats interactive bar chart with fixed-height
//!    top caption row (zero layout wrap jitter), hover highlighting that never dims non-zero
//!    bars when hovering an empty column, and overlap-free X-axis label thinning.
//! 2. [`RecordPlayer`] / [`record_player`] — Spinning vinyl disc with micro-grooves, rotating
//!    specular sheen, center spindle hole, and a radiant 48-band log-FFT circular aura ring.
//! 3. [`EqCurve`] / [`eq_curve`] — Interactive 10-band parametric EQ spline (`32 Hz .. 16 kHz`,
//!    `-12 ..= +12 dB`) with left-button-only drag lock, top-edge dB readout flip, and
//!    double-click reset to `0.0 dB`.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::marker::PhantomData;
use std::time::{Duration, Instant};

use iced::alignment;
use iced::border;
use iced::font;
use iced::mouse;
use iced::widget::{canvas, text};
use iced::window;
use iced::{
    Color, Element, Font, Length, Pixels, Point, Radians, Rectangle, Renderer, Size, Theme,
};
use ytmusic_audio::SpectrumFrame;
use ytmusic_core::{BarPoint, EQ_FREQUENCIES, LEVEL_BANDS, duration_text};

use crate::theme::Palette;

// ============================================================================
// Shared Color & Math Utilities
// ============================================================================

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
// 1. BarChart — Listening Stats Interactive Canvas Bar Chart
// ============================================================================

const BAR_CAPTION_HEIGHT: f32 = 24.0;
const BAR_PAD_TOP: f32 = BAR_CAPTION_HEIGHT + 10.0;
const BAR_PAD_BOTTOM: f32 = 24.0;
const BAR_PAD_RIGHT: f32 = 28.0;

/// Interactive Listening Stats bar chart element.
///
/// Renders horizontal gridlines, Y-axis peak duration, evenly spaced rounded-top vertical bars,
/// intelligently thinned X-axis labels with generous right padding, and a fixed-height top
/// caption row inside the canvas so hovering never introduces layout wrap jitter.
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
        let pad_left = (size.width * 0.24).clamp(36.0, 64.0);
        let pad_right = ((size.width - pad_left) * 0.25).clamp(12.0, BAR_PAD_RIGHT);
        let plot_left = pad_left;
        let plot_right = size.width - pad_right;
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
        let min_label_pitch = (max_chars as f32 * 6.5 + 14.0).max(30.0);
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

        // 1. Fixed top caption row inside the canvas (fixed vertical space -> zero wrap jitter).
        let caption_y = BAR_CAPTION_HEIGHT * 0.5;
        let dot_x = 5.0;
        let text_x = 15.0;
        let max_caption_chars = (((layout.width - text_x - 8.0) / 6.8).floor() as usize).max(12);

        let (dot_color, caption_text, caption_color, caption_font) = match hovered {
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
                let dot = if bar.seconds > 0 {
                    p.accent_hover
                } else {
                    p.ink3.scale_alpha(0.65)
                };
                (
                    dot,
                    truncate_single_line(&full, max_caption_chars),
                    p.ink,
                    medium_font(),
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
                    p.border_strong.scale_alpha(0.75),
                    truncate_single_line(&full, max_caption_chars),
                    p.ink3,
                    Font::DEFAULT,
                )
            }
        };

        frame.fill(
            &canvas::Path::circle(Point::new(dot_x, caption_y), 3.0),
            dot_color,
        );
        frame.fill_text(canvas::Text {
            content: caption_text,
            position: Point::new(text_x, caption_y),
            max_width: (layout.width - text_x - 4.0).max(20.0),
            color: caption_color,
            size: Pixels(11.5),
            font: caption_font,
            align_x: text::Alignment::Left,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Auto,
            ..canvas::Text::default()
        });

        // 2. Horizontal subtle gridlines + Y-axis labels.
        let dashed_grid = canvas::Stroke {
            style: canvas::Style::Solid(p.border.scale_alpha(0.85)),
            width: 1.0,
            line_dash: canvas::LineDash {
                segments: &[3.0, 4.0],
                offset: 0,
            },
            ..canvas::Stroke::default()
        };
        let faint_grid = canvas::Stroke {
            style: canvas::Style::Solid(p.border.scale_alpha(0.45)),
            width: 1.0,
            line_dash: canvas::LineDash {
                segments: &[2.0, 5.0],
                offset: 0,
            },
            ..canvas::Stroke::default()
        };

        // Top (max) gridline.
        frame.stroke(
            &canvas::Path::line(
                Point::new(layout.plot_left, layout.plot_top),
                Point::new(layout.plot_right, layout.plot_top),
            ),
            dashed_grid,
        );

        // Mid (50%) gridline.
        let mid_y = layout.plot_top + layout.plot_height() * 0.5;
        frame.stroke(
            &canvas::Path::line(
                Point::new(layout.plot_left, mid_y),
                Point::new(layout.plot_right, mid_y),
            ),
            dashed_grid,
        );

        // Quarter gridlines when vertical height is generous.
        if layout.plot_height() >= 110.0 {
            for frac in [0.25_f32, 0.75] {
                let y = layout.plot_top + layout.plot_height() * frac;
                frame.stroke(
                    &canvas::Path::line(
                        Point::new(layout.plot_left, y),
                        Point::new(layout.plot_right, y),
                    ),
                    faint_grid,
                );
            }
        }

        // Baseline (0).
        frame.stroke(
            &canvas::Path::line(
                Point::new(layout.plot_left, layout.plot_bottom),
                Point::new(layout.plot_right, layout.plot_bottom),
            ),
            canvas::Stroke::default()
                .with_color(p.border_strong.scale_alpha(0.75))
                .with_width(1.0),
        );

        // Y-axis max / mid / zero labels.
        let y_label_x = layout.plot_left - 8.0;
        if max_secs > 0 {
            frame.fill_text(canvas::Text {
                content: duration_text(max_secs),
                position: Point::new(y_label_x, layout.plot_top),
                max_width: y_label_x.max(20.0),
                color: p.ink3,
                size: Pixels(10.0),
                font: Font::DEFAULT,
                align_x: text::Alignment::Right,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });

            if max_secs >= 120 && layout.plot_height() >= 68.0 {
                frame.fill_text(canvas::Text {
                    content: duration_text(max_secs / 2),
                    position: Point::new(y_label_x, mid_y),
                    max_width: y_label_x.max(20.0),
                    color: p.ink3.scale_alpha(0.80),
                    size: Pixels(10.0),
                    font: Font::DEFAULT,
                    align_x: text::Alignment::Right,
                    align_y: alignment::Vertical::Center,
                    shaping: text::Shaping::Auto,
                    ..canvas::Text::default()
                });
            }
        }

        frame.fill_text(canvas::Text {
            content: "0".to_string(),
            position: Point::new(y_label_x, layout.plot_bottom),
            max_width: y_label_x.max(16.0),
            color: p.ink3.scale_alpha(0.85),
            size: Pixels(10.0),
            font: Font::DEFAULT,
            align_x: text::Alignment::Right,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Auto,
            ..canvas::Text::default()
        });

        if self.bars.is_empty() {
            return vec![frame.into_geometry()];
        }

        // 3. Evenly spaced rounded-top vertical bars.
        // CRITICAL: hovering a 0-second column must NOT dim non-zero bars!
        let hovered_has_value =
            hovered.is_some_and(|idx| self.bars.get(idx).is_some_and(|b| b.seconds > 0));

        let count = self.bars.len();
        let slot_w = layout.slot_width(count);
        let gap = (slot_w * 0.28).clamp(2.0, 12.0);
        let bar_w = (slot_w - gap).clamp(2.0, 44.0);
        let plot_h = layout.plot_height();

        for (i, bar) in self.bars.iter().enumerate() {
            let is_hovered = hovered == Some(i);
            let slot_x = layout.plot_left + i as f32 * slot_w;
            let bar_x = slot_x + (slot_w - bar_w) * 0.5;

            // Subtle vertical column wash on the hovered slot (even for 0-second days).
            if is_hovered {
                let col_pad = (slot_w * 0.08).min(3.0);
                let col_w = (slot_w - col_pad * 2.0).max(bar_w);
                let col_x = slot_x + (slot_w - col_w) * 0.5;
                let backdrop = canvas::Path::rounded_rectangle(
                    Point::new(col_x, layout.plot_top),
                    Size::new(col_w, plot_h),
                    border::Radius::new(4.0),
                );
                let wash_alpha = if p.dark { 0.055 } else { 0.045 };
                frame.fill(&backdrop, with_alpha(p.ink, wash_alpha));
            }

            if bar.seconds == 0 {
                // Delicate resting baseline tick for empty columns.
                let nub_h = 2.0_f32.min(plot_h);
                let nub = canvas::Path::rounded_rectangle(
                    Point::new(bar_x, layout.plot_bottom - nub_h),
                    Size::new(bar_w, nub_h),
                    border::Radius {
                        top_left: 1.0,
                        top_right: 1.0,
                        bottom_right: 0.0,
                        bottom_left: 0.0,
                    },
                );
                let nub_color = if is_hovered {
                    p.ink3.scale_alpha(0.60)
                } else {
                    p.border_strong.scale_alpha(0.45)
                };
                frame.fill(&nub, nub_color);
                continue;
            }

            let ratio = (bar.seconds as f32 / max_secs.max(1) as f32).clamp(0.0, 1.0);
            let bar_h = (ratio * plot_h).clamp(4.0, plot_h);
            let bar_top = layout.plot_bottom - bar_h;
            let top_r = (bar_w * 0.34).clamp(1.5, 6.5).min(bar_h * 0.5);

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

            if is_hovered {
                // Brighter active hover highlight with soft top-down luminance gradient.
                let highlight_top = if p.dark {
                    lerp_color(p.accent_hover, Color::WHITE, 0.14)
                } else {
                    p.accent_hover
                };
                let bar_grad = canvas::gradient::Linear::new(
                    Point::new(bar_x, bar_top),
                    Point::new(bar_x, layout.plot_bottom),
                )
                .add_stop(0.0, highlight_top)
                .add_stop(1.0, p.accent.scale_alpha(0.92));

                // Soft luminous halo behind the hovered bar.
                let halo_expand = 1.5;
                let halo_top = (bar_top - halo_expand).max(layout.plot_top);
                let halo_h = (layout.plot_bottom - halo_top).max(1.0);
                let halo_path = canvas::Path::rounded_rectangle(
                    Point::new(bar_x - halo_expand, halo_top),
                    Size::new(bar_w + halo_expand * 2.0, halo_h),
                    border::Radius {
                        top_left: top_r + 1.0,
                        top_right: top_r + 1.0,
                        bottom_right: 0.0,
                        bottom_left: 0.0,
                    },
                );
                frame.fill(&halo_path, with_alpha(p.accent_hover, 0.22));
                frame.fill(&bar_path, bar_grad);
            } else if hovered_has_value {
                // Another non-zero bar is actively hovered -> soften inactive bars.
                let dimmed = canvas::gradient::Linear::new(
                    Point::new(bar_x, bar_top),
                    Point::new(bar_x, layout.plot_bottom),
                )
                .add_stop(0.0, p.accent.scale_alpha(0.46))
                .add_stop(1.0, p.accent.scale_alpha(0.30));
                frame.fill(&bar_path, dimmed);
            } else {
                // No hover, or hovering a 0-second column -> full vibrant bars (never dimmed!).
                let normal = canvas::gradient::Linear::new(
                    Point::new(bar_x, bar_top),
                    Point::new(bar_x, layout.plot_bottom),
                )
                .add_stop(0.0, p.accent)
                .add_stop(1.0, p.accent.scale_alpha(0.76));
                frame.fill(&bar_path, normal);
            }
        }

        // 4. Intelligently thinned X-axis labels with right-edge anti-clip guard.
        let label_y = layout.plot_bottom + 12.0;
        let label_indices = layout.x_label_indices(self.bars);

        for idx in label_indices {
            let label = self.bars[idx].label.trim();
            if label.is_empty() {
                continue;
            }
            let cx = layout.bar_center_x(idx, count);
            let est_half_w = label.chars().count() as f32 * 3.4;

            let (pos_x, align_x) = if cx + est_half_w > layout.width - 4.0 {
                (layout.width - 4.0, text::Alignment::Right)
            } else if cx - est_half_w < layout.plot_left - 2.0 {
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
                size: Pixels(10.0),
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
// 2. RecordPlayer — Spinning Vinyl Disc + 48-Band Log-FFT Radial Aura Ring
// ============================================================================

/// Configuration and live audio telemetry for [`record_player`].
#[derive(Debug, Clone)]
pub struct RecordPlayerProps {
    pub spectrum: SpectrumFrame,
    pub playing: bool,
    pub angle_rad: f32,
    pub palette: Palette,
    pub size: f32,
}

/// Sleek spinning vinyl record + radiant 48-band log-FFT circular spectrum element.
///
/// Designed to layer cleanly behind and around circular album artwork in Stage / Now Playing
/// while remaining visually complete standalone with concentric micro-grooves, rotating
/// specular sheen, and a crisp center spindle hole.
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
            let pt = Point::new(
                center.x + outer_radius * a.cos(),
                center.y + outer_radius * a.sin(),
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
            let pt = Point::new(
                center.x + inner_radius * a.cos(),
                center.y + inner_radius * a.sin(),
            );
            b.line_to(pt);
        }
        b.close();
    })
}

/// Smoothly maps all 48 bands around 360° by interleaving even bands on the right semicircle
/// and odd bands on the left semicircle so low frequencies meet low frequencies and highs meet
/// highs with zero angular discontinuity seam.
fn radial_band_level(bands: &[f32; LEVEL_BANDS], slot: usize) -> f32 {
    let half = LEVEL_BANDS / 2;
    let band_idx = if slot < half {
        (slot * 2).min(LEVEL_BANDS - 1)
    } else {
        let mirror = LEVEL_BANDS - 1 - slot;
        (mirror * 2 + 1).min(LEVEL_BANDS - 1)
    };

    let prev_idx = band_idx.saturating_sub(1);
    let next_idx = (band_idx + 1).min(LEVEL_BANDS - 1);

    let prev = sanitize_unit(bands[prev_idx]);
    let curr = sanitize_unit(bands[band_idx]);
    let next = sanitize_unit(bands[next_idx]);

    (prev * 0.18 + curr * 0.64 + next * 0.18).clamp(0.0, 1.0)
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
        let angle = sanitize_angle(self.props.angle_rad);

        let playing = self.props.playing;
        let kick = if playing {
            sanitize_unit(self.props.spectrum.kick)
        } else {
            0.0
        };
        let rms = if playing {
            sanitize_unit(self.props.spectrum.rms)
        } else {
            0.0
        };

        let r_vinyl = (r_max * 0.72).max(8.0);
        let r_label = (r_vinyl * 0.52).max(4.0);
        let r_fft_base = r_vinyl + (r_max * 0.028).max(2.0);
        let max_bar_len = (r_max - r_fft_base - 3.0).max(2.0);

        // 1. Ambient outer kick-reactive aura behind the spectrum ring.
        let outer_aura_r = (r_fft_base + max_bar_len * (0.48 + 0.28 * kick)).min(r_max - 1.0);
        let outer_aura_alpha = if playing {
            0.055 + 0.085 * kick + 0.03 * rms
        } else {
            0.035
        };
        frame.fill(
            &canvas::Path::circle(center, outer_aura_r),
            with_alpha(p.glow[0], outer_aura_alpha),
        );

        let inner_aura_r = (r_fft_base + max_bar_len * (0.20 + 0.14 * kick)).min(r_max - 1.0);
        let inner_aura_alpha = if playing { 0.075 + 0.095 * kick } else { 0.04 };
        frame.fill(
            &canvas::Path::circle(center, inner_aura_r),
            with_alpha(p.accent, inner_aura_alpha),
        );

        // 2. Outer 48-band radiant circular FFT spectrum (or calm ring at rest when paused).
        if playing {
            // Subtle breathing anchor ring at the base of the radial bars.
            frame.stroke(
                &canvas::Path::circle(center, (r_fft_base - 1.5).max(1.0)),
                canvas::Stroke::default()
                    .with_color(with_alpha(p.accent, 0.24 + 0.22 * kick))
                    .with_width(1.2),
            );

            let bar_stroke_w = (TAU * r_fft_base / LEVEL_BANDS as f32 * 0.42).clamp(1.6, 5.0);
            let min_bar = (r_max * 0.022).clamp(2.0, 5.0);
            let step = TAU / LEVEL_BANDS as f32;

            for slot in 0..LEVEL_BANDS {
                let raw = radial_band_level(&self.props.spectrum.bands, slot);
                let boosted = (raw * (0.86 + 0.22 * kick) + kick * 0.035).clamp(0.0, 1.0);
                let shaped = boosted.powf(0.85);
                let bar_len = min_bar + shaped * (max_bar_len - min_bar).max(0.0);

                // Start at top (-PI/2) and step cleanly around 360 degrees.
                let theta = -FRAC_PI_2 + (slot as f32 + 0.5) * step;
                let cos_t = theta.cos();
                let sin_t = theta.sin();

                let p0 = Point::new(center.x + r_fft_base * cos_t, center.y + r_fft_base * sin_t);
                let p1 = Point::new(
                    center.x + (r_fft_base + bar_len) * cos_t,
                    center.y + (r_fft_base + bar_len) * sin_t,
                );
                let ray = canvas::Path::line(p0, p1);

                // Color shifts from glow[0] at quiet levels -> accent -> accent_hover at peaks.
                let bar_color = if shaped < 0.65 {
                    lerp_color(p.glow[0], p.accent, shaped / 0.65)
                } else {
                    lerp_color(p.accent, p.accent_hover, (shaped - 0.65) / 0.35)
                };

                // Soft bloom stroke behind active rays.
                if shaped > 0.14 {
                    frame.stroke(
                        &ray,
                        canvas::Stroke::default()
                            .with_color(with_alpha(p.glow[0], 0.11 + 0.14 * shaped))
                            .with_width(bar_stroke_w * 2.1)
                            .with_line_cap(canvas::LineCap::Round),
                    );
                }

                frame.stroke(
                    &ray,
                    canvas::Stroke::default()
                        .with_color(with_alpha(bar_color, 0.48 + 0.50 * shaped))
                        .with_width(bar_stroke_w)
                        .with_line_cap(canvas::LineCap::Round),
                );
            }
        } else {
            // Smooth calm resting halo ring when !playing.
            let calm_r = (r_fft_base + max_bar_len * 0.12).min(r_max - 2.0);
            frame.stroke(
                &canvas::Path::circle(center, calm_r),
                canvas::Stroke::default()
                    .with_color(with_alpha(p.glow[0], 0.14))
                    .with_width(4.0),
            );
            frame.stroke(
                &canvas::Path::circle(center, calm_r),
                canvas::Stroke::default()
                    .with_color(with_alpha(p.accent, 0.28))
                    .with_width(1.4),
            );
            frame.stroke(
                &canvas::Path::circle(center, (r_fft_base - 1.5).max(1.0)),
                canvas::Stroke::default()
                    .with_color(p.border_strong.scale_alpha(0.35))
                    .with_width(0.9),
            );
        }

        // 3. Spinning Vinyl Disc body.
        // Drop shadow lip directly beneath the vinyl perimeter.
        frame.fill(
            &canvas::Path::circle(Point::new(center.x, center.y + 2.0), r_vinyl + 1.0),
            Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.42 } else { 0.20 }),
        );

        let vinyl_dark = lerp_color(Color::from_rgb(0.045, 0.045, 0.055), p.well, 0.25);
        let vinyl_mid = lerp_color(Color::from_rgb(0.105, 0.105, 0.12), p.surface, 0.18);
        let vinyl_grad = canvas::gradient::Linear::new(
            Point::new(center.x - r_vinyl, center.y - r_vinyl),
            Point::new(center.x + r_vinyl, center.y + r_vinyl),
        )
        .add_stop(0.0, vinyl_mid)
        .add_stop(0.5, vinyl_dark)
        .add_stop(1.0, vinyl_mid);

        frame.fill(&canvas::Path::circle(center, r_vinyl), vinyl_grad);

        // 4. Rotating specular light sheen (two opposing glossy wedges rotating with angle_rad).
        let sheen_inner = r_label + 1.5;
        let sheen_outer = r_vinyl - 1.5;
        if sheen_outer > sheen_inner + 2.0 {
            let sheen_base = angle + 0.42;
            for offset in [0.0_f32, PI] {
                let a_center = sheen_base + offset;
                let wide_wedge = annular_wedge_path(
                    center,
                    sheen_inner,
                    sheen_outer,
                    a_center - 0.44,
                    a_center + 0.44,
                    16,
                );
                frame.fill(&wide_wedge, Color::from_rgba(1.0, 1.0, 1.0, 0.045));

                let core_wedge = annular_wedge_path(
                    center,
                    sheen_inner,
                    sheen_outer,
                    a_center - 0.15,
                    a_center + 0.15,
                    10,
                );
                frame.fill(&core_wedge, Color::from_rgba(1.0, 1.0, 1.0, 0.07));

                let chroma_wedge = annular_wedge_path(
                    center,
                    sheen_inner,
                    sheen_outer,
                    a_center + 0.12,
                    a_center + 0.30,
                    8,
                );
                frame.fill(&chroma_wedge, with_alpha(p.accent, 0.055));
            }
        }

        // 5. Subtle concentric vinyl micro-grooves + rotating groove glints.
        let groove_inner = r_label + (r_vinyl - r_label) * 0.09;
        let groove_outer = r_vinyl * 0.965;
        if groove_outer > groove_inner + 3.0 {
            let groove_count = 12usize;
            for i in 0..groove_count {
                let t = i as f32 / (groove_count - 1) as f32;
                let r = groove_inner + t * (groove_outer - groove_inner);
                let is_track_gap = i == 4 || i == 8;
                let (color, width) = if is_track_gap {
                    (Color::from_rgba(0.0, 0.0, 0.0, 0.32), 1.4)
                } else if i % 2 == 0 {
                    (Color::from_rgba(1.0, 1.0, 1.0, 0.048), 0.75)
                } else {
                    (Color::from_rgba(0.0, 0.0, 0.0, 0.22), 0.85)
                };
                frame.stroke(
                    &canvas::Path::circle(center, r),
                    canvas::Stroke::default()
                        .with_color(color)
                        .with_width(width),
                );

                // Crisp rotating highlight glints on selected grooves so spin reads immediately.
                if i % 3 == 1 {
                    for opp in [0.0_f32, PI] {
                        let start = angle + 0.25 + opp + (i as f32 * 0.03);
                        let end = start + 0.34;
                        let glint = canvas::Path::new(|b| {
                            b.arc(canvas::path::Arc {
                                center,
                                radius: r,
                                start_angle: Radians(start),
                                end_angle: Radians(end),
                            });
                        });
                        frame.stroke(
                            &glint,
                            canvas::Stroke::default()
                                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.11))
                                .with_width(0.9)
                                .with_line_cap(canvas::LineCap::Round),
                        );
                    }
                }
            }
        }

        // Outer vinyl bevel rim.
        frame.stroke(
            &canvas::Path::circle(center, r_vinyl - 0.5),
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.13))
                .with_width(1.0),
        );

        // 6. Center record label area & spindle hole (sits cleanly behind circular Stage art).
        let label_bg = lerp_color(p.surface, p.accent, 0.18);
        frame.fill(&canvas::Path::circle(center, r_label), label_bg);
        frame.stroke(
            &canvas::Path::circle(center, r_label),
            canvas::Stroke::default()
                .with_color(with_alpha(p.accent, 0.35))
                .with_width(1.2),
        );
        if r_label > 10.0 {
            frame.stroke(
                &canvas::Path::circle(center, r_label * 0.84),
                canvas::Stroke::default()
                    .with_color(p.border_strong.scale_alpha(0.35))
                    .with_width(0.8),
            );
            // Subtle rotating orientation dot on the inner label track.
            let marker_r = r_label * 0.68;
            let marker_pt = Point::new(
                center.x + marker_r * angle.cos(),
                center.y + marker_r * angle.sin(),
            );
            frame.fill(
                &canvas::Path::circle(marker_pt, (r_vinyl * 0.018).clamp(1.5, 3.0)),
                with_alpha(p.accent, 0.55),
            );
        }

        // Center spindle hole + subtle metallic collar.
        let r_spindle = (r_vinyl * 0.068).clamp(2.5, 8.5).min(r_label * 0.45);
        frame.fill(
            &canvas::Path::circle(center, r_spindle + 1.4),
            Color::from_rgba(1.0, 1.0, 1.0, 0.16),
        );
        frame.fill(&canvas::Path::circle(center, r_spindle), p.well);
        frame.stroke(
            &canvas::Path::circle(center, r_spindle),
            canvas::Stroke::default()
                .with_color(p.border_strong.scale_alpha(0.70))
                .with_width(1.0),
        );

        vec![frame.into_geometry()]
    }
}

// ============================================================================
// 3. EqCurve — Interactive 10-Band Parametric EQ Spline Canvas
// ============================================================================

const EQ_BANDS: usize = 10;
const EQ_MIN_DB: f32 = -12.0;
const EQ_MAX_DB: f32 = 12.0;
const EQ_CANVAS_HEIGHT: f32 = 192.0;
const EQ_FLIP_THRESHOLD_DB: f32 = 8.0;
const EQ_DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);
const EQ_DOUBLE_CLICK_MAX_DIST: f32 = 10.0;
const EQ_HANDLE_DIRECT_HIT_RADIUS: f32 = 7.0;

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
        let pad_right = 18.0_f32.min(size.width * 0.10);
        let pad_top = 20.0_f32.min(size.height * 0.18);
        let pad_bottom = 28.0_f32.min(size.height * 0.24);

        let plot_left = pad_left;
        let plot_right = size.width - pad_right;
        let plot_top = pad_top;
        let plot_bottom = size.height - pad_bottom;

        if plot_right - plot_left < 36.0 || plot_bottom - plot_top < 24.0 {
            return None;
        }

        let inner_inset = ((plot_right - plot_left) * 0.03).clamp(6.0, 14.0);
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
            if dist <= 15.0 && best_handle.is_none_or(|(_, best)| dist < best) {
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

        // 1. Horizontal ±12 / ±6 / 0 dB reference lines + Y labels.
        let dashed_ref = canvas::Stroke {
            style: canvas::Style::Solid(p.border.scale_alpha(0.85 * dim)),
            width: 1.0,
            line_dash: canvas::LineDash {
                segments: &[3.0, 4.0],
                offset: 0,
            },
            ..canvas::Stroke::default()
        };
        let zero_line_stroke = canvas::Stroke::default()
            .with_color(p.border_strong.scale_alpha(0.75 * dim))
            .with_width(1.1);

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
                if is_zero {
                    zero_line_stroke
                } else {
                    dashed_ref
                },
            );

            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(layout.plot_left - 7.0, y),
                max_width: (layout.plot_left - 2.0).max(16.0),
                color: if is_zero {
                    p.ink2.scale_alpha(dim)
                } else {
                    p.ink3.scale_alpha(0.85 * dim)
                },
                size: Pixels(9.5),
                font: Font::DEFAULT,
                align_x: text::Alignment::Right,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        // 2. Subtle vertical band guide lines + bottom frequency labels (32 .. 16k).
        let freq_label_y = layout.plot_bottom + 15.0;
        for (i, &hz) in EQ_FREQUENCIES.iter().enumerate() {
            let x = layout.band_x(i);
            let is_active = active_band == Some(i);

            frame.stroke(
                &canvas::Path::line(
                    Point::new(x, layout.plot_top),
                    Point::new(x, layout.plot_bottom),
                ),
                canvas::Stroke::default()
                    .with_color(if is_active {
                        with_alpha(p.accent, if is_dragging { 0.42 } else { 0.26 })
                    } else {
                        p.border.scale_alpha(0.50 * dim)
                    })
                    .with_width(if is_active { 1.25 } else { 0.85 }),
            );

            frame.fill_text(canvas::Text {
                content: format_eq_freq(hz),
                position: Point::new(x, freq_label_y),
                max_width: 36.0,
                color: if is_active {
                    p.ink
                } else {
                    p.ink3.scale_alpha(dim)
                },
                size: Pixels(10.0),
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

        // 3. Smooth Catmull-Rom spline + soft translucent gradient fill to 0 dB line.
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
            p.ink3.scale_alpha(0.50)
        };

        let fill_gradient = canvas::gradient::Linear::new(
            Point::new(0.0, layout.plot_top),
            Point::new(0.0, layout.plot_bottom),
        )
        .add_stop(
            0.0,
            with_alpha(curve_color, if enabled { 0.30 } else { 0.11 }),
        )
        .add_stop(
            0.5,
            with_alpha(curve_color, if enabled { 0.03 } else { 0.015 }),
        )
        .add_stop(
            1.0,
            with_alpha(curve_color, if enabled { 0.24 } else { 0.09 }),
        );

        for lobe in build_zero_bounded_fill_lobes(&segments, y_zero) {
            frame.fill(&lobe, fill_gradient);
        }

        let spline_path = canvas::Path::new(|b| {
            b.move_to(pts[0]);
            for seg in &segments {
                b.bezier_curve_to(seg.c1, seg.c2, seg.to);
            }
        });

        // Subtle luminous curve bloom when enabled.
        if enabled {
            frame.stroke(
                &spline_path,
                canvas::Stroke::default()
                    .with_color(with_alpha(p.accent, 0.18))
                    .with_width(6.0)
                    .with_line_cap(canvas::LineCap::Round)
                    .with_line_join(canvas::LineJoin::Round),
            );
        }

        frame.stroke(
            &spline_path,
            canvas::Stroke::default()
                .with_color(curve_color)
                .with_width(if enabled { 2.3 } else { 1.7 })
                .with_line_cap(canvas::LineCap::Round)
                .with_line_join(canvas::LineJoin::Round),
        );

        // 4. Draggable band nodes.
        for (i, &node) in pts.iter().enumerate() {
            let is_active = active_band == Some(i);
            let is_band_dragging = enabled && state.dragging_band == Some(i);

            if is_active {
                let halo_r = if is_band_dragging { 12.0 } else { 9.5 };
                frame.fill(
                    &canvas::Path::circle(node, halo_r),
                    with_alpha(p.accent, if is_band_dragging { 0.24 } else { 0.14 }),
                );
            }

            let radius = if !enabled {
                3.6
            } else if is_band_dragging {
                6.2
            } else if is_active {
                5.4
            } else {
                4.4
            };

            let fill_color = if enabled && is_active {
                p.accent_hover
            } else {
                p.surface
            };
            let stroke_color = if !enabled {
                p.ink3.scale_alpha(0.55)
            } else if is_active {
                p.on_accent
            } else {
                p.accent
            };

            frame.fill(&canvas::Path::circle(node, radius), fill_color);
            frame.stroke(
                &canvas::Path::circle(node, radius),
                canvas::Stroke::default()
                    .with_color(stroke_color)
                    .with_width(if is_active { 1.8 } else { 2.0 }),
            );
        }

        // 5. Floating dB readout pill for hovered/dragged band (flips below when gain > 8.0 dB).
        if let Some(band) = active_band {
            let gain = gains[band];
            let node = pts[band];
            let (pill_pos, pill_size) = layout.readout_pill_rect(node, gain);

            let pill_path =
                canvas::Path::rounded_rectangle(pill_pos, pill_size, border::Radius::new(6.0));
            let pill_bg = if p.dark {
                with_alpha(p.raise2, 0.96)
            } else {
                with_alpha(p.surface, 0.96)
            };
            frame.fill(&pill_path, pill_bg);
            frame.stroke(
                &pill_path,
                canvas::Stroke::default()
                    .with_color(with_alpha(p.accent, if is_dragging { 0.85 } else { 0.55 }))
                    .with_width(1.0),
            );

            frame.fill_text(canvas::Text {
                content: format_db_readout(gain),
                position: Point::new(
                    pill_pos.x + pill_size.width * 0.5,
                    pill_pos.y + pill_size.height * 0.5,
                ),
                max_width: pill_size.width,
                color: p.ink,
                size: Pixels(10.5),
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

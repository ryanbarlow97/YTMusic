//! Interactive GPU-accelerated `iced::widget::canvas` visual widgets for `ytmusic-ui`:
//!
//! 1. [`BarChart`] / [`bar_chart`] — Open-canvas, borderless Listening Stats bar chart matching
//!    `BarChart.vue`: title and readout of the hovered bar on one line, `9%` horizontal grid hairlines, `22%` bottom baseline, left-aligned Y-axis labels at
//!    `plot_right + 10px` inside a `72px` right gutter, crisp solid accent bars capped at `26px`
//!    with `4px` rounded tops, `0.42` sibling dimming only on non-zero hovers, and overlap-free
//!    X-axis label thinning.
//! 2. [`RecordPlayer`] / [`record_player`] — The record of the full screen player with the music around
//!    it, as in `RecordPlayer.vue`.
//! 3. [`progress_ring`] — How much of an album or playlist is downloaded.

use std::f32::consts::{FRAC_PI_2, TAU};

use iced::alignment;
use iced::border;
use iced::mouse;
use iced::widget::{canvas, text};
use iced::{Color, Element, Length, Pixels, Point, Radians, Rectangle, Renderer, Size, Theme};
use ytmusic_audio::SpectrumFrame;
use ytmusic_core::{BarPoint, LEVEL_BANDS, duration_text};

use crate::theme::{FONT_BOLD, FONT_MEDIUM, FONT_REGULAR, Palette};
use crate::widgets::fit_title::text_width;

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
fn with_alpha(color: Color, alpha: f32) -> Color {
    Color {
        a: sanitize_unit(alpha),
        ..color
    }
}

// ============================================================================
// 1. BarChart — Open-Canvas Listening Stats Interactive Bar Chart
// ============================================================================

const BAR_CAPTION_HEIGHT: f32 = 28.0;
const BAR_PAD_TOP: f32 = BAR_CAPTION_HEIGHT + 18.0;
const BAR_PLOT_HEIGHT: f32 = 190.0;
const BAR_PAD_BOTTOM: f32 = 28.0;
const BAR_RIGHT_GUTTER: f32 = 72.0;
const BAR_Y_LABEL_GAP: f32 = 10.0;
const BAR_MAX_WIDTH: f32 = 26.0;
const BAR_TOP_RADIUS: f32 = 4.0;
const BAR_MIN_HEIGHT: f32 = 3.0;
const BAR_SIBLING_DIM_ALPHA: f32 = 0.42;

/// Bars under a title. What the pointer is on is read out at the other end of the title's line.
pub fn bar_chart<'a, M: 'a>(
    title: &'a str,
    bars: &'a [BarPoint],
    palette: Palette,
) -> Element<'a, M> {
    canvas(BarChart {
        title,
        bars,
        palette,
    })
    .width(Length::Fill)
    .height(Length::Fixed(
        BAR_PAD_TOP + BAR_PLOT_HEIGHT + BAR_PAD_BOTTOM,
    ))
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
    title: &'a str,
    bars: &'a [BarPoint],
    palette: Palette,
}

#[inline]
fn bar_fill_color(p: Palette, is_hovered: bool, dim_sibling: bool) -> Color {
    if is_hovered {
        p.accent_hover
    } else if dim_sibling {
        with_alpha(p.accent, BAR_SIBLING_DIM_ALPHA)
    } else {
        p.accent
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
        let plot_top = BAR_PAD_TOP.min(size.height * 0.36);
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

    /// Chooses non-overlapping X-axis label indices.
    ///
    /// Preserves sparse pre-thinned labels (such as 24-hour `"00:00"`, `"06:00"`, `"12:00"`,
    /// `"18:00"` buckets) without dropping them to a fixed stride, while thinning dense
    /// every-column labels (always keeping the first and last columns when space permits).
    fn x_label_indices(self, bars: &[BarPoint]) -> Vec<usize> {
        let count = bars.len();
        if count == 0 {
            return Vec::new();
        }

        let labeled: Vec<usize> = bars
            .iter()
            .enumerate()
            .filter_map(|(idx, b)| (!b.label.trim().is_empty()).then_some(idx))
            .collect();
        if labeled.is_empty() {
            return Vec::new();
        }
        if labeled.len() == 1 {
            return labeled;
        }

        let max_chars = labeled
            .iter()
            .map(|&idx| bars[idx].label.trim().chars().count())
            .max()
            .unwrap_or(1)
            .max(1);
        let slot_w = self.slot_width(count);
        let min_label_pitch = max_chars as f32 * 7.0 + 4.0;

        // Pre-thinned / sparse labels (e.g. Time-of-day `"00:00"`, `"06:00"`, `"12:00"`, `"18:00"`):
        // greedily keep every labeled bucket whose center stays at least `min_label_pitch` apart.
        if labeled.len() < count {
            let mut indices = Vec::with_capacity(labeled.len());
            let mut last_x: Option<f32> = None;
            for idx in labeled {
                let cx = self.bar_center_x(idx, count);
                if last_x.is_none_or(|prev| cx - prev >= min_label_pitch) {
                    indices.push(idx);
                    last_x = Some(cx);
                }
            }
            return indices;
        }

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

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let hovering = cursor.position_in(bounds).is_some_and(|local| {
            BarChartLayout::compute(bounds.size())
                .and_then(|layout| layout.hit_test(local, self.bars.len()))
                .is_some()
        });
        if hovering {
            mouse::Interaction::Pointer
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
        let p = self.palette;

        let Some(layout) = BarChartLayout::compute(bounds.size()) else {
            return vec![frame.into_geometry()];
        };

        let hovered = state.hovered.filter(|&idx| idx < self.bars.len());
        let max_secs = self.bars.iter().map(|b| b.seconds).max().unwrap_or(0);
        let (top_secs, grid_values) = nice_bar_scale(max_secs);

        // 1. Subtle 9% ink horizontal hairlines + left-aligned Y-axis labels at `plot_right + 10px`
        //    matching `BarChart.vue` (`left: 100%; padding-left: 10px; font-size: 12px; color: var(--ink-3)`).
        let grid_stroke = canvas::Stroke::default()
            .with_color(with_alpha(p.ink, 0.09))
            .with_width(1.0);
        let y_label_x = layout.plot_right + BAR_Y_LABEL_GAP;
        let y_label_max_w = (layout.width - y_label_x).max(20.0);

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
                position: Point::new(y_label_x, y),
                max_width: y_label_max_w,
                color: p.ink3,
                size: Pixels(12.0),
                font: FONT_REGULAR,
                align_x: text::Alignment::Left,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        // Bottom X-axis baseline hairline ONLY (`22%` ink, exact `BarChart.vue` baseline).
        frame.stroke(
            &canvas::Path::line(
                Point::new(layout.plot_left, layout.plot_bottom),
                Point::new(layout.plot_right, layout.plot_bottom),
            ),
            canvas::Stroke::default()
                .with_color(with_alpha(p.ink, 0.22))
                .with_width(1.0),
        );

        // 2. The title, and what the pointer is on at the other end of the line
        let caption = |content: String, x, align_x, color, size: f32, font| canvas::Text {
            content,
            // On one line with the title, which is larger
            position: Point::new(x, BAR_CAPTION_HEIGHT / 2.0 + (20.0 - size) * 0.3),
            color,
            size: Pixels(size),
            font,
            align_x,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Auto,
            ..canvas::Text::default()
        };
        let (left, right) = (text::Alignment::Left, text::Alignment::Right);
        frame.fill_text(caption(
            self.title.to_owned(),
            layout.plot_left,
            left,
            p.ink,
            20.0,
            FONT_BOLD,
        ));
        if let Some(bar) = hovered.map(|idx| &self.bars[idx]) {
            let time = duration_text(bar.seconds);
            let name_end = layout.width - text_width(&time, 14.0, FONT_BOLD) - 10.0;
            frame.fill_text(caption(time, layout.width, right, p.ink, 14.0, FONT_BOLD));
            frame.fill_text(caption(
                bar.tooltip.clone(),
                name_end,
                right,
                p.ink2,
                14.0,
                FONT_REGULAR,
            ));
        }

        if self.bars.is_empty() {
            return vec![frame.into_geometry()];
        }

        // 3. Crisp solid `palette.accent` bars capped at 26px width with 4px rounded top corners
        //    and flat bottom (matching `BarChart.vue`): lifts cleanly to `palette.accent_hover`
        //    when hovered and dims siblings to `0.42` opacity only when hovering a non-zero bar.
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

            let dim_sibling = hovered_has_value && !is_hovered;
            frame.fill(&bar_path, bar_fill_color(p, is_hovered, dim_sibling));
        }

        // 4. Clean, overlap-free X-axis labels (`top: calc(100% + 8px)`, `12px`, `var(--ink-3)`,
        //    brightening to `var(--ink)` on hover).
        let label_y = layout.plot_bottom + 8.0;
        let label_indices = layout.x_label_indices(self.bars);

        for idx in label_indices {
            let label = self.bars[idx].label.trim();
            if label.is_empty() {
                continue;
            }
            let cx = layout.bar_center_x(idx, count);
            let est_half_w = label.chars().count() as f32 * 3.7;

            let (pos_x, align_x) = if cx - est_half_w < layout.plot_left {
                (layout.plot_left, text::Alignment::Left)
            } else if cx + est_half_w > layout.plot_right + 14.0 {
                (layout.plot_right, text::Alignment::Right)
            } else {
                (cx, text::Alignment::Center)
            };

            let is_hovered = hovered == Some(idx);
            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(pos_x, label_y),
                max_width: 96.0,
                color: if is_hovered { p.ink } else { p.ink3 },
                size: Pixels(12.0),
                font: if is_hovered {
                    FONT_MEDIUM
                } else {
                    FONT_REGULAR
                },
                align_x,
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Auto,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

// ============================================================================
// 2. RecordPlayer
// ============================================================================

const RECORD_SPOKES: usize = 144;
/// How much of the widget the record itself takes up.
pub const RECORD_SHARE: f32 = 0.808;
/// How much of the record its label takes up.
pub const LABEL_SHARE: f32 = 0.47;
/// The dark edge around the label.
const LABEL_EDGE: f32 = 5.0;

const VINYL: Color = rgb8(0x14, 0x12, 0x12);
const VINYL_RIDGE: Color = rgb8(0x1f, 0x1c, 0x1c);
const VINYL_GROOVE: Color = rgb8(0x12, 0x10, 0x10);
const LABEL_COLLAR: Color = rgb8(0x0c, 0x0a, 0x0a);

/// A record and, around it, the music as 144 lines. The label goes on top.
#[derive(Debug, Clone)]
pub struct RecordPlayer {
    pub spectrum: SpectrumFrame,
    pub playing: bool,
    pub accent: Color,
}

pub fn record_player<'a, M: 'a>(record: RecordPlayer, side: f32) -> Element<'a, M> {
    canvas(record)
        .width(Length::Fixed(side))
        .height(Length::Fixed(side))
        .into()
}

/// How much of a download is done, as a ring that fills up from its top.
pub fn progress_ring<'a, M: 'a>(percent: u8, palette: Palette) -> Element<'a, M> {
    const SIZE: f32 = 38.0;
    canvas(ProgressRing { percent, palette })
        .width(SIZE)
        .height(SIZE)
        .into()
}

struct ProgressRing {
    percent: u8,
    palette: Palette,
}

impl<M> canvas::Program<M> for ProgressRing {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        const RADIUS: f32 = 16.0;
        let stroke = |color: Color| {
            canvas::Stroke::default()
                .with_width(2.5)
                .with_line_cap(canvas::LineCap::Round)
                .with_color(color)
        };
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let center = frame.center();
        let rest = canvas::Path::circle(center, RADIUS);
        frame.stroke(&rest, stroke(with_alpha(self.palette.ink, 0.18)));
        if self.percent > 0 {
            let share = f32::from(self.percent.min(100)) / 100.0;
            let done = canvas::Path::new(|path| {
                path.arc(canvas::path::Arc {
                    center,
                    radius: RADIUS,
                    start_angle: Radians(-FRAC_PI_2),
                    end_angle: Radians(TAU * share - FRAC_PI_2),
                });
            });
            frame.stroke(&done, stroke(self.palette.accent));
        }
        vec![frame.into_geometry()]
    }
}

/// A part of a ring between two angles.
fn ring_part(center: Point, inner: f32, outer: f32, from: f32, to: f32) -> canvas::Path {
    const STEPS: u8 = 16;
    let at = |radius: f32, step: u8| {
        let (sin, cos) = (from + (to - from) * f32::from(step) / f32::from(STEPS)).sin_cos();
        Point::new(center.x + radius * cos, center.y + radius * sin)
    };
    canvas::Path::new(|path| {
        path.move_to(at(outer, 0));
        (1..=STEPS).for_each(|step| path.line_to(at(outer, step)));
        (0..=STEPS)
            .rev()
            .for_each(|step| path.line_to(at(inner, step)));
        path.close();
    })
}

/// Light on the record that is strongest at `peak` and gone at both ends, as in a `conic-gradient` from
/// 24 degrees. All three are shares of a turn.
fn draw_sheen(
    frame: &mut canvas::Frame,
    inner: f32,
    outer: f32,
    ends: [f32; 2],
    peak: f32,
    strength: f32,
) {
    const LAYERS: u8 = 20;
    let turn = |share: f32| (share * 360.0 + 24.0 - 90.0).to_radians();
    let alpha = 1.0 - (1.0 - strength).powf(1.0 / f32::from(LAYERS));
    for layer in 0..LAYERS {
        let reach = (f32::from(layer) + 0.5) / f32::from(LAYERS);
        let [from, to] = ends.map(|end| turn(peak + (end - peak) * reach));
        let part = ring_part(frame.center(), inner, outer, from, to);
        frame.fill(&part, Color::from_rgba(1.0, 1.0, 1.0, alpha));
    }
}

fn draw_record(frame: &mut canvas::Frame) {
    let center = frame.center();
    let radius = frame.width().min(frame.height()) * RECORD_SHARE / 2.0;
    let label = radius * LABEL_SHARE;
    let ring = |radius: f32| canvas::Path::circle(center, radius);
    let stroke = |color: Color, width: f32| {
        canvas::Stroke::default()
            .with_color(color)
            .with_width(width)
    };

    frame.fill(&ring(radius), VINYL);
    let mut groove = (label / 4.0).floor() * 4.0;
    while groove + 4.0 < radius {
        frame.stroke(&ring(groove + 2.3), stroke(VINYL_RIDGE, 1.1));
        frame.stroke(&ring(groove + 3.6), stroke(VINYL_GROOVE, 1.1));
        groove += 4.0;
    }
    let edge = Color::from_rgba(1.0, 1.0, 1.0, 0.09);
    frame.stroke(
        &ring(radius * 0.987),
        stroke(edge, (radius * 0.008).max(1.0)),
    );

    let inner = radius * 0.481;
    draw_sheen(frame, inner, radius, [0.05, 0.16], 0.10, 0.17);
    draw_sheen(frame, inner, radius, [0.49, 0.64], 0.57, 0.13);
    frame.fill(&ring(label + LABEL_EDGE), LABEL_COLLAR);
}

/// How loud it is at one of the lines. Both halves mirror each other, with the bass at the bottom.
fn spoke_level(bands: &[f32; LEVEL_BANDS], spoke: usize) -> f32 {
    let share = (spoke as f32 / RECORD_SPOKES as f32 * 2.0 - 1.0).abs();
    let place = (1.0 - share) * (LEVEL_BANDS - 1) as f32;
    let low = (place.floor() as usize).min(LEVEL_BANDS - 1);
    let high = (low + 1).min(LEVEL_BANDS - 1);
    let (from, to) = (sanitize_unit(bands[low]), sanitize_unit(bands[high]));
    from + (to - from) * (place - low as f32)
}

impl<M> canvas::Program<M> for RecordPlayer {
    /// The record looks the same all the time, so it is only drawn once.
    type State = canvas::Cache;

    fn draw(
        &self,
        record: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let record = record.draw(renderer, bounds.size(), draw_record);

        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        let center = frame.center();
        let inner = side * 0.418;
        let lines = canvas::Path::new(|path| {
            for spoke in 0..RECORD_SPOKES {
                let level = if self.playing {
                    spoke_level(&self.spectrum.bands, spoke)
                } else {
                    0.0
                };
                let far = inner + 1.0 + side * 0.068 * level.powf(1.7);
                let (sin, cos) = (spoke as f32 / RECORD_SPOKES as f32 * TAU + FRAC_PI_2).sin_cos();
                path.move_to(Point::new(center.x + cos * inner, center.y + sin * inner));
                path.line_to(Point::new(center.x + cos * far, center.y + sin * far));
            }
        });
        frame.stroke(
            &lines,
            canvas::Stroke::default()
                .with_color(self.accent)
                .with_width((side * 0.0062).max(2.0))
                .with_line_cap(canvas::LineCap::Round),
        );
        vec![record, frame.into_geometry()]
    }
}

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
            assert!(x1 - x0 >= 38.0, "labels too close: {x0} vs {x1}");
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
    fn bar_chart_uses_solid_accent_and_dims_siblings_to_42_percent() {
        for dark in [true, false] {
            let p = Palette::build(crate::theme::Seed::DEFAULT, dark);

            let rest = bar_fill_color(p, false, false);
            assert_eq!(rest, p.accent);
            assert!((rest.a - 1.0).abs() < 1e-6);

            let hovered = bar_fill_color(p, true, false);
            assert_eq!(hovered, p.accent_hover);
            assert!((hovered.a - 1.0).abs() < 1e-6);

            let dimmed = bar_fill_color(p, false, true);
            assert!((dimmed.r - p.accent.r).abs() < 1e-6);
            assert!((dimmed.g - p.accent.g).abs() < 1e-6);
            assert!((dimmed.b - p.accent.b).abs() < 1e-6);
            assert!((dimmed.a - BAR_SIBLING_DIM_ALPHA).abs() < 1e-6);
        }
    }

    #[test]
    fn bar_chart_preserves_sparse_hour_labels() {
        let hour_bars: Vec<BarPoint> = (0..24)
            .map(|h| BarPoint {
                key: format!("{h:02}"),
                label: if h % 6 == 0 {
                    format!("{h:02}:00")
                } else {
                    String::new()
                },
                tooltip: format!("{h:02}:00 to {:02}:00", (h + 1) % 24),
                seconds: if h == 12 { 3600 } else { 0 },
            })
            .collect();

        for width in [340.0_f32, 440.0, 520.0, 720.0] {
            let layout = BarChartLayout::compute(Size::new(width, 176.0)).expect("valid layout");
            assert_eq!(
                layout.x_label_indices(&hour_bars),
                vec![0, 6, 12, 18],
                "sparse hour labels dropped at width {width}"
            );
        }
    }

    #[test]
    fn the_lines_around_the_record_mirror_each_other_with_the_bass_at_the_bottom() {
        let bands = std::array::from_fn(|band| band as f32 / (LEVEL_BANDS - 1) as f32);
        assert!(spoke_level(&bands, 0).abs() < 1e-5);
        assert!((spoke_level(&bands, RECORD_SPOKES / 2) - 1.0).abs() < 1e-5);
        for spoke in 1..RECORD_SPOKES / 2 {
            let (left, right) = (
                spoke_level(&bands, spoke),
                spoke_level(&bands, RECORD_SPOKES - spoke),
            );
            assert!((left - right).abs() < 1e-5, "{spoke}: {left} and {right}");
        }
        assert_eq!(spoke_level(&[f32::NAN; LEVEL_BANDS], 12), 0.0);
    }
}

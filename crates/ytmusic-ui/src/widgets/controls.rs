//! Interactive precision controls for `ytmusic-ui`:
//!
//! - [`styled_slider`]: Minimal custom-styled `iced::widget::slider` with a 4px
//!   track (`palette.ink` at rest transitioning to `palette.accent` on
//!   hover/drag), crisp 12px circular white handle, zero layout shift, and a
//!   strictly inert disabled mode.
//! - [`SeekBar`] / [`seek_bar`]: Precision `iced::widget::canvas` scrubbing bar
//!   with 4px→6px hover track expansion (zero outer layout shift), hover-only
//!   13px white circular knob, A–B loop overlay band and 2px tick markers,
//!   floating hover preview timestamp pill, and immediate mid-drag disable
//!   abort.
//! - [`toggle_switch`]: Borderless pill-shaped toggle switch (`size(24.0)`)
//!   with high-contrast circular knob across Dark and Light palettes.
//! - [`icon_button`]: Borderless circular ghost icon button with transparent
//!   rest state, subtle `palette.ink` hover/press washes, and accent active
//!   coloring without rings or fills.
//! - [`play_disc_button`]: Bold circular accent play/pause button with soft
//!   drop shadow using [`crate::icons::play_optical`] and
//!   [`crate::icons::pause`].
//! - [`dock_play_button`]: Crisp `palette.ink` circular play/pause button with
//!   `palette.well` icon for transport docks, stage controls, and miniplayer.
//! - [`keybind_chip`] & [`format_keybind`]: Settings shortcut keycap row with
//!   live `"Press keys…"` recording outline and inline clear control.

use std::ops::RangeInclusive;

use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::alignment;
use iced::border;
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::mouse;
use iced::touch;
use iced::widget::{Row, button, canvas, container, slider, space, text, toggler};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Pixels, Point,
    Rectangle, Renderer, Shadow, Size, Theme,
};
use ytmusic_core::clock;

use crate::icons;
use crate::theme::Palette;

/// Fixed outer height for [`styled_slider`] so thumb hover/drag growth never
/// shifts surrounding layouts.
const SLIDER_HEIGHT: f32 = 18.0;

/// Track thickness of [`styled_slider`].
const SLIDER_RAIL_WIDTH: f32 = 4.0;

/// Pill height for [`toggle_switch`] (`size(24.0)` yields a ~48×24 pill).
const TOGGLE_HEIGHT: f32 = 24.0;

/// Default fallback height for [`seek_bar`] when `SeekBarProps::height` is
/// non-positive or non-finite.
const DEFAULT_SEEK_BAR_HEIGHT: f32 = 20.0;

/// Horizontal inset at both ends of [`SeekBar`] so the circular knob never
/// clips at `0%` or `100%`.
const SEEK_TRACK_INSET: f32 = 7.0;

// ---------------------------------------------------------------------------
// 1. styled_slider
// ---------------------------------------------------------------------------

/// Minimal custom-styled `iced::widget::slider` with a thin 4px rounded track
/// (`palette.ink` fill at rest transitioning to `palette.accent` on hover/drag),
/// crisp 12px circular white handle without harsh borders, zero layout shift,
/// and a dimmed, strictly non-interactive disabled state that never emits
/// `on_change` or `on_release`.
pub fn styled_slider<'a, M: Clone + 'a>(
    range: RangeInclusive<f32>,
    value: f32,
    step: f32,
    disabled: bool,
    palette: Palette,
    on_change: impl Fn(f32) -> M + 'a,
    on_release: Option<M>,
) -> Element<'a, M> {
    let (start, end) = (*range.start(), *range.end());
    let (lo, hi) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };

    let safe_value = if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        lo
    };

    let safe_step = if step.is_finite() && step > 0.0 {
        step
    } else {
        ((hi - lo) / 100.0).max(1e-4)
    };

    let mut widget = slider(lo..=hi, safe_value, on_change)
        .step(safe_step)
        .width(Length::Fill)
        .height(SLIDER_HEIGHT)
        .style(slider_style(palette, disabled));

    if !disabled && let Some(release_msg) = on_release {
        widget = widget.on_release(release_msg);
    }

    if disabled {
        InertWrapper {
            content: widget.into(),
        }
        .into()
    } else {
        widget.into()
    }
}

fn slider_style(
    palette: Palette,
    disabled: bool,
) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    let rail_border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: (SLIDER_RAIL_WIDTH * 0.5).into(),
    };
    let handle_border_width = if palette.dark { 0.0 } else { 0.75 };
    let handle_border_color = if palette.dark {
        Color::TRANSPARENT
    } else {
        palette.ink.scale_alpha(0.16)
    };

    move |_theme, status| {
        if disabled {
            return slider::Style {
                rail: slider::Rail {
                    backgrounds: (
                        palette.ink.scale_alpha(0.24).into(),
                        palette.ink.scale_alpha(0.10).into(),
                    ),
                    width: SLIDER_RAIL_WIDTH,
                    border: rail_border,
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 6.0 },
                    background: palette.ink3.scale_alpha(0.42).into(),
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                },
            };
        }

        let (filled, unfilled, radius) = match status {
            slider::Status::Active => (palette.ink, palette.ink.scale_alpha(0.16), 6.0),
            slider::Status::Hovered => (palette.accent, palette.ink.scale_alpha(0.22), 7.0),
            slider::Status::Dragged => (palette.accent, palette.ink.scale_alpha(0.22), 7.5),
        };

        slider::Style {
            rail: slider::Rail {
                backgrounds: (filled.into(), unfilled.into()),
                width: SLIDER_RAIL_WIDTH,
                border: rail_border,
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius },
                background: Color::WHITE.into(),
                border_width: handle_border_width,
                border_color: handle_border_color,
            },
        }
    }
}

/// Thin widget wrapper that renders its child identically at the same layout
/// bounds while blocking all input events so disabled sliders cannot emit
/// `on_change` or `on_release`.
struct InertWrapper<'a, M> {
    content: Element<'a, M>,
}

impl<M> Widget<M, Theme, Renderer> for InertWrapper<'_, M> {
    fn tag(&self) -> tree::Tag {
        struct InertTag;
        tree::Tag::of::<InertTag>()
    }

    fn state(&self) -> tree::State {
        tree::State::None
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            mouse::Cursor::Unavailable,
            viewport,
        );
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        _event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        // Intentionally inert: never forwards events or emits messages.
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::NotAllowed
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, M: 'a> From<InertWrapper<'a, M>> for Element<'a, M> {
    fn from(wrapper: InertWrapper<'a, M>) -> Self {
        Self::new(wrapper)
    }
}

// ---------------------------------------------------------------------------
// 2. SeekBar & seek_bar
// ---------------------------------------------------------------------------

/// Visual and behavioral configuration for [`SeekBar`] / [`seek_bar`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeekBarProps {
    pub position_secs: f64,
    pub duration_secs: f64,
    pub disabled: bool,
    pub loop_a: Option<f64>,
    pub loop_b: Option<f64>,
    pub show_hover_time: bool,
    pub height: f32,
    pub palette: Palette,
}

/// Internal interaction state persisted across frames by [`SeekBar`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SeekBarState {
    dragging: bool,
    drag_ratio: f64,
    hovered: bool,
    hover_x: Option<f32>,
    hover_ratio: f64,
}

impl SeekBarState {
    /// Returns `true` when the user is actively dragging the scrub handle.
    #[must_use]
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Returns `true` when the pointer is currently hovering the seek bar.
    #[must_use]
    pub fn is_hovered(&self) -> bool {
        self.hovered
    }
}

/// Precision interactive canvas program implementing a media scrubbing bar
/// with A–B loop visualization, hover preview timestamp pill, and mid-drag
/// disable abort.
pub struct SeekBar<'a, M> {
    props: SeekBarProps,
    on_scrub: Box<dyn Fn(f64) -> M + 'a>,
    on_commit: Box<dyn Fn(f64) -> M + 'a>,
}

impl<'a, M> SeekBar<'a, M> {
    /// Creates a new [`SeekBar`] canvas program.
    pub fn new(
        props: SeekBarProps,
        on_scrub: impl Fn(f64) -> M + 'a,
        on_commit: impl Fn(f64) -> M + 'a,
    ) -> Self {
        Self {
            props,
            on_scrub: Box::new(on_scrub),
            on_commit: Box::new(on_commit),
        }
    }

    #[inline]
    fn has_valid_duration(&self) -> bool {
        self.props.duration_secs.is_finite() && self.props.duration_secs > 0.0
    }

    #[inline]
    fn is_interactive(&self) -> bool {
        !self.props.disabled && self.has_valid_duration()
    }
}

/// Builds a precision interactive scrubbing bar element backed by [`SeekBar`].
///
/// - Renders a minimal 4px track (`palette.ink @ 0.16` rail, crisp `palette.ink`
///   progress fill) that expands to 6px and shifts to `palette.accent` on
///   hover/drag inside fixed `props.height` bounds (zero outer layout shift).
/// - Keeps the scrub thumb cleanly hidden at rest, revealing a crisp 13px white
///   circular knob only on hover or drag.
/// - Highlights active `loop_a..loop_b` spans with a subtle `palette.accent @ 0.32`
///   overlay band and crisp 2px vertical A/B tick markers.
/// - Displays a floating borderless hover timestamp pill above the cursor when
///   `props.show_hover_time && hovered && duration_secs > 0.0`.
/// - Immediately aborts any in-progress drag if `props.disabled` becomes `true`,
///   suppressing subsequent `on_scrub` and `on_commit` messages.
pub fn seek_bar<'a, M: Clone + 'a>(
    props: SeekBarProps,
    on_scrub: impl Fn(f64) -> M + 'a,
    on_commit: impl Fn(f64) -> M + 'a,
) -> Element<'a, M> {
    let height = if props.height.is_finite() && props.height > 0.0 {
        props.height
    } else {
        DEFAULT_SEEK_BAR_HEIGHT
    };

    canvas(SeekBar::new(props, on_scrub, on_commit))
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
}

impl<M> canvas::Program<M> for SeekBar<'_, M> {
    type State = SeekBarState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        // Mid-drag disable abort: immediately cancel drag & hover state and emit
        // zero scrub/commit events when disabled or duration becomes invalid.
        if !self.is_interactive() {
            let was_active = state.dragging || state.hovered || state.hover_x.is_some();
            state.dragging = false;
            state.hovered = false;
            state.hover_x = None;
            return was_active.then(canvas::Action::request_redraw);
        }

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_over(bounds) {
                    let ratio = x_to_ratio(pos.x, bounds);
                    state.dragging = true;
                    state.drag_ratio = ratio;
                    state.hovered = true;
                    state.hover_x = Some((pos.x - bounds.x).clamp(0.0, bounds.width));
                    state.hover_ratio = ratio;

                    let secs = ratio_to_secs(ratio, self.props.duration_secs);
                    return Some(canvas::Action::publish((self.on_scrub)(secs)).and_capture());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state.dragging {
                    let pos = cursor.land().position().unwrap_or(*position);
                    let ratio = x_to_ratio(pos.x, bounds);
                    state.drag_ratio = ratio;
                    state.hovered = cursor.is_over(bounds);
                    state.hover_x = Some((pos.x - bounds.x).clamp(0.0, bounds.width));
                    state.hover_ratio = ratio;

                    let secs = ratio_to_secs(ratio, self.props.duration_secs);
                    return Some(canvas::Action::publish((self.on_scrub)(secs)).and_capture());
                }

                if let Some(local) = cursor.position_in(bounds) {
                    let ratio = x_to_ratio(bounds.x + local.x, bounds);
                    let changed = !state.hovered
                        || state
                            .hover_x
                            .is_none_or(|prev| (prev - local.x).abs() > 0.25);
                    state.hovered = true;
                    state.hover_x = Some(local.x);
                    state.hover_ratio = ratio;
                    return changed.then(canvas::Action::request_redraw);
                } else if state.hovered || state.hover_x.is_some() {
                    state.hovered = false;
                    state.hover_x = None;
                    return Some(canvas::Action::request_redraw());
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    state.dragging = false;
                    if let Some(pos) = cursor.land().position() {
                        state.drag_ratio = x_to_ratio(pos.x, bounds);
                        if cursor.is_over(bounds) {
                            state.hovered = true;
                            state.hover_x = Some((pos.x - bounds.x).clamp(0.0, bounds.width));
                            state.hover_ratio = state.drag_ratio;
                        } else {
                            state.hovered = false;
                            state.hover_x = None;
                        }
                    } else {
                        state.hovered = false;
                        state.hover_x = None;
                    }

                    let secs = ratio_to_secs(state.drag_ratio, self.props.duration_secs);
                    return Some(canvas::Action::publish((self.on_commit)(secs)).and_capture());
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if !state.dragging && (state.hovered || state.hover_x.is_some()) {
                    state.hovered = false;
                    state.hover_x = None;
                    return Some(canvas::Action::request_redraw());
                }
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    let ratio = x_to_ratio(position.x, bounds);
                    state.dragging = true;
                    state.drag_ratio = ratio;
                    state.hovered = true;
                    state.hover_x = Some((position.x - bounds.x).clamp(0.0, bounds.width));
                    state.hover_ratio = ratio;

                    let secs = ratio_to_secs(ratio, self.props.duration_secs);
                    return Some(canvas::Action::publish((self.on_scrub)(secs)).and_capture());
                }
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                if state.dragging {
                    let ratio = x_to_ratio(position.x, bounds);
                    state.drag_ratio = ratio;
                    state.hover_x = Some((position.x - bounds.x).clamp(0.0, bounds.width));
                    state.hover_ratio = ratio;

                    let secs = ratio_to_secs(ratio, self.props.duration_secs);
                    return Some(canvas::Action::publish((self.on_scrub)(secs)).and_capture());
                }
            }
            Event::Touch(touch::Event::FingerLifted { position, .. }) => {
                if state.dragging {
                    state.dragging = false;
                    state.hovered = false;
                    state.hover_x = None;
                    state.drag_ratio = x_to_ratio(position.x, bounds);

                    let secs = ratio_to_secs(state.drag_ratio, self.props.duration_secs);
                    return Some(canvas::Action::publish((self.on_commit)(secs)).and_capture());
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) if state.dragging => {
                state.dragging = false;
                state.hovered = false;
                state.hover_x = None;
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
        cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let p = self.props.palette;
        let interactive = self.is_interactive();
        let dragging = interactive && state.dragging;
        let hovered = interactive && (state.hovered || cursor.is_over(bounds));
        let active_visual = hovered || dragging;

        let (track_left, track_width) = track_span(bounds.width);
        let track_h: f32 = if active_visual { 6.0 } else { 4.0 };
        let track_cy = bounds.height * 0.5;
        let track_y = track_cy - track_h * 0.5;
        let track_radius = border::Radius::from(track_h * 0.5);

        let progress_ratio = if dragging {
            state.drag_ratio.clamp(0.0, 1.0)
        } else {
            secs_to_ratio(self.props.position_secs, self.props.duration_secs)
        };
        let progress_x = track_left + (progress_ratio as f32) * track_width;

        // Compute optional hover / drag preview ratio & floating timestamp pill layout.
        let hover_preview = if interactive && self.props.show_hover_time && active_visual {
            let preview_ratio = if dragging {
                Some(state.drag_ratio.clamp(0.0, 1.0))
            } else {
                cursor
                    .position_in(bounds)
                    .map(|pt| x_to_ratio(bounds.x + pt.x, bounds))
                    .or_else(|| state.hover_x.map(|_| state.hover_ratio.clamp(0.0, 1.0)))
            };
            preview_ratio.map(|ratio| {
                let anchor_x = track_left + (ratio as f32) * track_width;
                let label = clock(ratio_to_secs(ratio, self.props.duration_secs));
                let rect = tooltip_layout(anchor_x, track_cy, bounds, &label);
                (label, rect)
            })
        } else {
            None
        };

        // Expand clip bounds upward only when rendering the floating timestamp pill
        // so the canvas layout height remains strictly fixed (zero layout shift).
        let top_clip = hover_preview
            .as_ref()
            .map_or(0.0, |(_, rect)| (rect.y - 4.0).min(0.0));
        let clip_bounds = Rectangle {
            x: 0.0,
            y: top_clip,
            width: bounds.width,
            height: bounds.height - top_clip,
        };

        let mut frame = canvas::Frame::with_bounds(renderer, clip_bounds);

        // 1. Base unfilled track.
        let base_track_color = if self.props.disabled {
            p.ink.scale_alpha(0.10)
        } else if active_visual {
            p.ink.scale_alpha(0.20)
        } else {
            p.ink.scale_alpha(0.16)
        };
        if track_width > 0.5 {
            let bg_path = canvas::Path::rounded_rectangle(
                Point::new(track_left, track_y),
                Size::new(track_width, track_h),
                track_radius,
            );
            frame.fill(&bg_path, base_track_color);
        }

        // 2. Active progress fill: crisp `palette.ink` at rest, `palette.accent` on hover/drag.
        let fill_w = (progress_x - track_left).max(0.0);
        if fill_w > 0.5 {
            let fill_color = if self.props.disabled {
                p.ink.scale_alpha(0.28)
            } else if active_visual {
                p.accent
            } else {
                p.ink
            };
            let fill_path = canvas::Path::rounded_rectangle(
                Point::new(track_left, track_y),
                Size::new(fill_w, track_h),
                track_radius,
            );
            frame.fill(&fill_path, fill_color);
        }

        // 3. A–B loop span overlay band (`palette.accent @ 0.32`) and crisp 2px A/B ticks.
        if self.has_valid_duration() {
            let (band_color, marker_color) = loop_colors(p, self.props.disabled);
            let tick_h = (track_h + 6.0).min((bounds.height - 2.0).max(track_h));
            let tick_y = track_cy - tick_h * 0.5;

            match normalized_loop_span(
                self.props.loop_a,
                self.props.loop_b,
                self.props.duration_secs,
            ) {
                LoopVisual::Span(a_ratio, b_ratio) => {
                    let ax = track_left + (a_ratio as f32) * track_width;
                    let bx = track_left + (b_ratio as f32) * track_width;
                    let span_w = (bx - ax).max(0.0);
                    if span_w > 0.5 {
                        let band_path = canvas::Path::rounded_rectangle(
                            Point::new(ax, track_y),
                            Size::new(span_w, track_h),
                            track_radius,
                        );
                        frame.fill(&band_path, band_color);
                    }

                    draw_loop_tick(&mut frame, ax, tick_y, tick_h, marker_color);
                    draw_loop_tick(&mut frame, bx, tick_y, tick_h, marker_color);
                }
                LoopVisual::SingleMarker(ratio) => {
                    let mx = track_left + (ratio as f32) * track_width;
                    draw_loop_tick(&mut frame, mx, tick_y, tick_h, marker_color);
                }
                LoopVisual::None => {}
            }
        }

        // 4. Crisp 13px circular white knob — strictly hidden at rest, revealed on hover/drag.
        if active_visual {
            let max_r = (bounds.height * 0.5 - 1.0).max(3.0);
            let thumb_r = 6.5_f32.min(max_r);
            let center = Point::new(progress_x, track_cy);

            let outer_shadow =
                canvas::Path::circle(Point::new(center.x, center.y + 1.5), thumb_r + 1.25);
            frame.fill(
                &outer_shadow,
                Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.18 } else { 0.10 }),
            );

            let inner_shadow =
                canvas::Path::circle(Point::new(center.x, center.y + 1.0), thumb_r + 0.5);
            frame.fill(
                &inner_shadow,
                Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.34 } else { 0.20 }),
            );

            let knob = canvas::Path::circle(center, thumb_r);
            frame.fill(&knob, Color::WHITE);
        }

        // 5. Floating borderless hover preview timestamp pill.
        if let Some((label, pill)) = hover_preview {
            let pill_radius = border::Radius::from(6.0);

            let shadow_path = canvas::Path::rounded_rectangle(
                Point::new(pill.x, pill.y + 2.0),
                pill.size(),
                pill_radius,
            );
            frame.fill(
                &shadow_path,
                Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.32 } else { 0.16 }),
            );

            let pill_path =
                canvas::Path::rounded_rectangle(pill.position(), pill.size(), pill_radius);
            frame.fill(&pill_path, p.ink);

            frame.fill_text(canvas::Text {
                content: label,
                position: Point::new(pill.x + pill.width * 0.5, pill.y + pill.height * 0.5),
                color: p.well,
                size: Pixels(11.0),
                font: Font::MONOSPACE,
                align_x: text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !self.is_interactive() {
            if cursor.is_over(bounds) {
                mouse::Interaction::NotAllowed
            } else {
                mouse::Interaction::default()
            }
        } else if state.dragging {
            if cfg!(target_os = "windows") {
                mouse::Interaction::Pointer
            } else {
                mouse::Interaction::Grabbing
            }
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LoopVisual {
    None,
    SingleMarker(f64),
    Span(f64, f64),
}

fn draw_loop_tick(frame: &mut canvas::Frame, x: f32, y: f32, height: f32, color: Color) {
    let tick = canvas::Path::rounded_rectangle(
        Point::new(x - 1.0, y),
        Size::new(2.0, height),
        border::Radius::from(1.0),
    );
    frame.fill(&tick, color);
}

fn loop_colors(p: Palette, disabled: bool) -> (Color, Color) {
    let band = if disabled {
        p.accent.scale_alpha(0.14)
    } else {
        p.accent.scale_alpha(0.32)
    };
    let marker = if disabled {
        p.accent.scale_alpha(0.38)
    } else {
        p.accent
    };
    (band, marker)
}

fn track_span(width: f32) -> (f32, f32) {
    let inset = (width * 0.25).clamp(0.0, SEEK_TRACK_INSET);
    let track_width = (width - 2.0 * inset).max(1.0);
    (inset, track_width)
}

fn x_to_ratio(point_x: f32, bounds: Rectangle) -> f64 {
    let (track_left, track_width) = track_span(bounds.width);
    let local_x = point_x - bounds.x;
    f64::from((local_x - track_left) / track_width).clamp(0.0, 1.0)
}

fn secs_to_ratio(secs: f64, duration_secs: f64) -> f64 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 || !secs.is_finite() {
        return 0.0;
    }
    (secs / duration_secs).clamp(0.0, 1.0)
}

fn ratio_to_secs(ratio: f64, duration_secs: f64) -> f64 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return 0.0;
    }
    let clamped = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (clamped * duration_secs).clamp(0.0, duration_secs)
}

fn normalized_loop_span(
    loop_a: Option<f64>,
    loop_b: Option<f64>,
    duration_secs: f64,
) -> LoopVisual {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return LoopVisual::None;
    }
    let a = loop_a
        .filter(|v| v.is_finite())
        .map(|v| secs_to_ratio(v, duration_secs));
    let b = loop_b
        .filter(|v| v.is_finite())
        .map(|v| secs_to_ratio(v, duration_secs));

    match (a, b) {
        (Some(ra), Some(rb)) => {
            if ra <= rb {
                LoopVisual::Span(ra, rb)
            } else {
                LoopVisual::Span(rb, ra)
            }
        }
        (Some(ra), None) => LoopVisual::SingleMarker(ra),
        (None, Some(rb)) => LoopVisual::SingleMarker(rb),
        (None, None) => LoopVisual::None,
    }
}

fn tooltip_layout(anchor_x: f32, track_cy: f32, bounds: Rectangle, label: &str) -> Rectangle {
    let pill_w = (label.len() as f32 * 7.2 + 16.0).max(40.0);
    let pill_h = 20.0;
    let max_x = (bounds.width - pill_w).max(0.0);
    let pill_x = (anchor_x - pill_w * 0.5).clamp(0.0, max_x);
    let desired_y = track_cy - 11.5 - pill_h;
    let pill_y = desired_y.max(-bounds.y + 2.0);
    Rectangle {
        x: pill_x,
        y: pill_y,
        width: pill_w,
        height: pill_h,
    }
}

// ---------------------------------------------------------------------------
// 3. toggle_switch
// ---------------------------------------------------------------------------

/// Borderless pill toggle switch (`size(24.0)`) with `palette.ink @ 0.16` off
/// track, `palette.accent` on track, crisp `palette.on_accent` / white circular
/// knob, and dimmed non-interactive disabled appearance.
pub fn toggle_switch<'a, M: 'a>(
    value: bool,
    disabled: bool,
    palette: Palette,
    on_toggle: impl Fn(bool) -> M + 'a,
) -> Element<'a, M> {
    toggler(value)
        .size(TOGGLE_HEIGHT)
        .spacing(0.0)
        .width(Length::Shrink)
        .on_toggle_maybe((!disabled).then_some(on_toggle))
        .style(toggler_style(palette))
        .into()
}

fn toggler_style(palette: Palette) -> impl Fn(&Theme, toggler::Status) -> toggler::Style {
    move |_theme, status| match status {
        toggler::Status::Active { is_toggled: true } => toggler::Style {
            background: palette.accent.into(),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: palette.on_accent.into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.12,
        },
        toggler::Status::Hovered { is_toggled: true } => toggler::Style {
            background: palette.accent_hover.into(),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: palette.on_accent.into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.12,
        },
        toggler::Status::Active { is_toggled: false } => toggler::Style {
            background: palette.ink.scale_alpha(0.16).into(),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: Color::WHITE.into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.12,
        },
        toggler::Status::Hovered { is_toggled: false } => toggler::Style {
            background: palette.ink.scale_alpha(0.24).into(),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: Color::WHITE.into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.12,
        },
        toggler::Status::Disabled { is_toggled: true } => toggler::Style {
            background: palette.accent.scale_alpha(0.32).into(),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: palette.on_accent.scale_alpha(0.55).into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.12,
        },
        toggler::Status::Disabled { is_toggled: false } => toggler::Style {
            background: palette.ink.scale_alpha(0.08).into(),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: Color::WHITE.scale_alpha(0.45).into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.12,
        },
    }
}

// ---------------------------------------------------------------------------
// 4. icon_button
// ---------------------------------------------------------------------------

/// Borderless circular ghost icon button (`size × size`, full pill radius)
/// with completely transparent rest state, subtle `palette.ink` hover/press
/// washes, pure `palette.accent` coloring when `active` (zero circles or
/// borders), and dimmed transparent disabled appearance when `on_press.is_none()`.
pub fn icon_button<'a, M: Clone + 'a>(
    icon: Element<'a, M>,
    size: f32,
    active: bool,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let size = if size.is_finite() && size > 0.0 {
        size
    } else {
        32.0
    };

    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(0.0)
        .on_press_maybe(on_press)
        .style(icon_button_style(palette, active))
        .into()
}

fn icon_button_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: if active { palette.accent } else { palette.ink2 },
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: if active { palette.accent } else { palette.ink },
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: if active { palette.accent } else { palette.ink },
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: if active {
                    palette.accent.scale_alpha(0.32)
                } else {
                    palette.ink2.scale_alpha(0.32)
                },
                border,
                ..button::Style::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// 5. play_disc_button & dock_play_button
// ---------------------------------------------------------------------------

/// Signature circular accent play/pause button using [`icons::play_optical`]
/// when paused and [`icons::pause`] when playing — borderless with a soft drop
/// shadow and guaranteed optical centering with zero layout jump between states.
pub fn play_disc_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let diameter = if diameter.is_finite() && diameter > 0.0 {
        diameter
    } else {
        40.0
    };
    let icon_size = (diameter * 0.44).round().clamp(12.0, 32.0);
    let icon_color = if on_press.is_some() {
        palette.on_accent
    } else {
        palette.on_accent.scale_alpha(0.55)
    };

    let glyph: Element<'a, M> = if playing {
        icons::pause(icon_size, icon_color).into()
    } else {
        icons::play_optical(icon_size, icon_color)
    };

    button(container(glyph).center(Length::Fill))
        .width(Length::Fixed(diameter))
        .height(Length::Fixed(diameter))
        .padding(0.0)
        .on_press_maybe(on_press)
        .style(play_disc_style(palette))
        .into()
}

fn play_disc_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let rest_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
        offset: iced::Vector::new(0.0, 8.0),
        blur_radius: 22.0,
    };
    let hover_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.42),
        offset: iced::Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    };
    let press_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
        offset: iced::Vector::new(0.0, 4.0),
        blur_radius: 12.0,
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(palette.accent)),
                text_color: palette.on_accent,
                border,
                shadow: rest_shadow,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.accent_hover)),
                text_color: palette.on_accent,
                border,
                shadow: hover_shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.accent.scale_alpha(0.90))),
                text_color: palette.on_accent,
                border,
                shadow: press_shadow,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(palette.accent.scale_alpha(0.38))),
                text_color: palette.on_accent.scale_alpha(0.55),
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

/// Crisp high-contrast circular play/pause button rendered as a borderless
/// `palette.ink` disc (off-white in Dark mode, near-black in Light mode) with
/// a `palette.well` icon — designed for transport bars, full-screen stage
/// controls, and the compact miniplayer.
pub fn dock_play_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let diameter = if diameter.is_finite() && diameter > 0.0 {
        diameter
    } else {
        40.0
    };
    let icon_size = (diameter * 0.44).round().clamp(12.0, 32.0);
    let icon_color = if on_press.is_some() {
        palette.well
    } else {
        palette.well.scale_alpha(0.55)
    };

    let glyph: Element<'a, M> = if playing {
        icons::pause(icon_size, icon_color).into()
    } else {
        icons::play_optical(icon_size, icon_color)
    };

    button(container(glyph).center(Length::Fill))
        .width(Length::Fixed(diameter))
        .height(Length::Fixed(diameter))
        .padding(0.0)
        .on_press_maybe(on_press)
        .style(dock_play_style(palette))
        .into()
}

fn dock_play_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = mix_color(palette.ink, palette.well, 0.12);
    let press_bg = mix_color(palette.ink, palette.well, 0.20);

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(palette.ink)),
                text_color: palette.well,
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: palette.well,
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: palette.well,
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.32))),
                text_color: palette.well.scale_alpha(0.55),
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

#[inline]
fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

// ---------------------------------------------------------------------------
// 6. keybind_chip & format_keybind
// ---------------------------------------------------------------------------

/// Clean Settings row displaying a shortcut action label on the left and a
/// tactile keycap badge on the right (or `"Press keys…"` in an accent outline
/// while `recording`), plus an inline clear `X` button whenever a binding is set.
pub fn keybind_chip<'a, M: Clone + 'a>(
    label: &'a str,
    binding: Option<&'a str>,
    recording: bool,
    palette: Palette,
    on_start_record: M,
    on_clear: M,
) -> Element<'a, M> {
    let trimmed_binding = binding.map(str::trim).filter(|s| !s.is_empty());
    let has_binding = trimmed_binding.is_some();

    let (badge_label, badge_font, badge_color): (&'a str, Font, Color) = if recording {
        ("Press keys…", Font::DEFAULT, palette.accent)
    } else if let Some(keys) = trimmed_binding {
        (keys, Font::MONOSPACE, palette.ink)
    } else {
        ("Not set", Font::DEFAULT, palette.ink3)
    };

    let badge = button(
        text(badge_label)
            .size(12.0)
            .font(badge_font)
            .color(badge_color),
    )
    .padding(Padding::from([5.0, 10.0]))
    .on_press(on_start_record)
    .style(keybind_badge_style(palette, recording, has_binding));

    let mut right_controls = Row::new()
        .spacing(6.0)
        .align_y(Alignment::Center)
        .push(badge);

    if has_binding {
        let clear_btn = icon_button(
            icons::close(13.0, palette.ink2).into(),
            26.0,
            false,
            palette,
            Some(on_clear),
        );
        right_controls = right_controls.push(clear_btn);
    }

    Row::new()
        .spacing(12.0)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .push(text(label).size(14.0).color(palette.ink))
        .push(space::horizontal())
        .push(right_controls)
        .into()
}

fn keybind_badge_style(
    palette: Palette,
    recording: bool,
    has_binding: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = 8.0.into();

        if recording {
            let base_tint = if palette.dark { 0.16 } else { 0.12 };
            let hover_tint = if palette.dark { 0.22 } else { 0.18 };
            let (bg, border_color) = match status {
                button::Status::Hovered | button::Status::Pressed => {
                    (palette.accent.scale_alpha(hover_tint), palette.accent_hover)
                }
                _ => (palette.accent.scale_alpha(base_tint), palette.accent),
            };

            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: palette.accent,
                border: Border {
                    color: border_color,
                    width: 1.5,
                    radius,
                },
                ..button::Style::default()
            };
        }

        if has_binding {
            let keycap_shadow = Shadow {
                color: palette.border,
                offset: iced::Vector::new(0.0, 1.0),
                blur_radius: 0.0,
            };

            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.border_strong,
                        width: 1.0,
                        radius,
                    },
                    shadow: keycap_shadow,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent.scale_alpha(0.65),
                        width: 1.0,
                        radius,
                    },
                    shadow: keycap_shadow,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.surface)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.surface.scale_alpha(0.50))),
                    text_color: palette.ink3,
                    border: Border {
                        color: palette.border.scale_alpha(0.50),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
            }
        } else {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.surface.scale_alpha(0.65))),
                    text_color: palette.ink3,
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink2,
                    border: Border {
                        color: palette.border_strong,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.border_strong,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.surface.scale_alpha(0.40))),
                    text_color: palette.ink3.scale_alpha(0.50),
                    border: Border {
                        color: palette.border.scale_alpha(0.40),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
            }
        }
    }
}

/// Converts a captured `iced::keyboard::Key` and `Modifiers` press into a
/// canonical shortcut string (e.g. `"Ctrl+Alt+P"`, `"Super+Shift+Right"`,
/// `"MediaPlayPause"`).
///
/// Returns `None` for bare modifier keys, `Escape` (used to cancel capture),
/// and unidentified/unsupported keys.
#[must_use]
pub fn format_keybind(key: &Key, modifiers: Modifiers) -> Option<String> {
    let main_token = match key.as_ref() {
        Key::Named(named) => match named {
            Named::Alt
            | Named::AltGraph
            | Named::CapsLock
            | Named::Control
            | Named::Fn
            | Named::FnLock
            | Named::Hyper
            | Named::Meta
            | Named::NumLock
            | Named::ScrollLock
            | Named::Shift
            | Named::Super
            | Named::Symbol
            | Named::SymbolLock
            | Named::Escape => return None,
            Named::ArrowUp => "Up".to_string(),
            Named::ArrowDown => "Down".to_string(),
            Named::ArrowLeft => "Left".to_string(),
            Named::ArrowRight => "Right".to_string(),
            Named::Space => "Space".to_string(),
            Named::Enter => "Enter".to_string(),
            Named::Tab => "Tab".to_string(),
            Named::Backspace => "Backspace".to_string(),
            Named::Delete => "Delete".to_string(),
            Named::Insert => "Insert".to_string(),
            Named::Home => "Home".to_string(),
            Named::End => "End".to_string(),
            Named::PageUp => "PageUp".to_string(),
            Named::PageDown => "PageDown".to_string(),
            Named::MediaPlayPause => "MediaPlayPause".to_string(),
            Named::MediaPlay => "MediaPlay".to_string(),
            Named::MediaPause => "MediaPause".to_string(),
            Named::MediaStop => "MediaStop".to_string(),
            Named::MediaTrackNext => "MediaTrackNext".to_string(),
            Named::MediaTrackPrevious => "MediaTrackPrevious".to_string(),
            Named::AudioVolumeUp => "AudioVolumeUp".to_string(),
            Named::AudioVolumeDown => "AudioVolumeDown".to_string(),
            Named::AudioVolumeMute => "AudioVolumeMute".to_string(),
            Named::F1 => "F1".to_string(),
            Named::F2 => "F2".to_string(),
            Named::F3 => "F3".to_string(),
            Named::F4 => "F4".to_string(),
            Named::F5 => "F5".to_string(),
            Named::F6 => "F6".to_string(),
            Named::F7 => "F7".to_string(),
            Named::F8 => "F8".to_string(),
            Named::F9 => "F9".to_string(),
            Named::F10 => "F10".to_string(),
            Named::F11 => "F11".to_string(),
            Named::F12 => "F12".to_string(),
            _ => return None,
        },
        Key::Character(raw) => {
            let mut chars = raw.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            match ch {
                'a'..='z' | 'A'..='Z' => ch.to_ascii_uppercase().to_string(),
                '0'..='9' => ch.to_string(),
                ' ' => "Space".to_string(),
                '-' => "Minus".to_string(),
                '=' => "Equal".to_string(),
                '[' => "BracketLeft".to_string(),
                ']' => "BracketRight".to_string(),
                ';' => "Semicolon".to_string(),
                '\'' => "Quote".to_string(),
                ',' => "Comma".to_string(),
                '.' => "Period".to_string(),
                '/' => "Slash".to_string(),
                '\\' => "Backslash".to_string(),
                '`' => "Backquote".to_string(),
                _ => return None,
            }
        }
        Key::Unidentified => return None,
    };

    let mut parts: Vec<String> = Vec::with_capacity(5);
    if modifiers.control() {
        parts.push("Ctrl".to_string());
    }
    if modifiers.alt() {
        parts.push("Alt".to_string());
    }
    if modifiers.logo() {
        parts.push("Super".to_string());
    }
    if modifiers.shift() {
        parts.push("Shift".to_string());
    }
    parts.push(main_token);

    Some(parts.join("+"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use iced::event;
    use iced::window;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Slide(f32),
        SlideRelease,
        Scrub(f64),
        Commit(f64),
        Toggle(bool),
        Press,
        Record,
        Clear,
    }

    enum NonCloneMsg {
        Toggled(#[allow(dead_code)] bool),
    }

    fn make_props(disabled: bool) -> SeekBarProps {
        SeekBarProps {
            position_secs: 45.0,
            duration_secs: 180.0,
            disabled,
            loop_a: Some(30.0),
            loop_b: Some(90.0),
            show_hover_time: true,
            height: 20.0,
            palette: Palette::default(),
        }
    }

    #[test]
    fn seek_bar_click_drag_and_commit_flow() {
        let bar = SeekBar::new(make_props(false), Msg::Scrub, Msg::Commit);
        let mut state = SeekBarState::default();
        let bounds = Rectangle {
            x: 10.0,
            y: 100.0,
            width: 214.0, // inset 7.0 on each side => exact 200.0px track
            height: 20.0,
        };

        // Press at midpoint (x = 10 + 7 + 100 = 117.0 => 50% of 180s = 90s)
        let press_pt = Point::new(117.0, 110.0);
        let action = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &bar,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(press_pt),
        )
        .expect("press should publish scrub");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        assert!(state.is_dragging());
        match msg {
            Some(Msg::Scrub(secs)) => assert!((secs - 90.0).abs() < 1e-3, "got {secs}"),
            other => panic!("expected Scrub(90.0), got {other:?}"),
        }

        // Drag vertically outside bounds to 75% (x = 10 + 7 + 150 = 167.0 => 135s)
        let drag_pt = Point::new(167.0, 40.0);
        let action = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &bar,
            &mut state,
            &Event::Mouse(mouse::Event::CursorMoved { position: drag_pt }),
            bounds,
            mouse::Cursor::Available(drag_pt),
        )
        .expect("drag move should publish scrub");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        assert!(state.is_dragging());
        match msg {
            Some(Msg::Scrub(secs)) => assert!((secs - 135.0).abs() < 1e-3, "got {secs}"),
            other => panic!("expected Scrub(135.0), got {other:?}"),
        }

        // Release commits final position and exits drag mode
        let action = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &bar,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(drag_pt),
        )
        .expect("release should publish commit");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        assert!(!state.is_dragging());
        match msg {
            Some(Msg::Commit(secs)) => assert!((secs - 135.0).abs() < 1e-3, "got {secs}"),
            other => panic!("expected Commit(135.0), got {other:?}"),
        }
    }

    #[test]
    fn seek_bar_aborts_mid_drag_immediately_when_disabled() {
        let enabled_bar = SeekBar::new(make_props(false), Msg::Scrub, Msg::Commit);
        let disabled_bar = SeekBar::new(make_props(true), Msg::Scrub, Msg::Commit);
        let mut state = SeekBarState::default();
        let bounds = Rectangle {
            x: 0.0,
            y: 50.0,
            width: 214.0,
            height: 20.0,
        };

        let start = Point::new(57.0, 60.0);
        let _ = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &enabled_bar,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(start),
        );
        assert!(state.is_dragging());

        // Mid-drag disable: CursorMoved must abort drag, emit NO message, and request redraw.
        let moved = Point::new(157.0, 60.0);
        let abort_action = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &disabled_bar,
            &mut state,
            &Event::Mouse(mouse::Event::CursorMoved { position: moved }),
            bounds,
            mouse::Cursor::Available(moved),
        )
        .expect("mid-drag disable should request redraw once");
        let (msg, redraw, _) = abort_action.into_inner();
        assert!(msg.is_none(), "must not emit scrub when disabled");
        assert_eq!(redraw, window::RedrawRequest::NextFrame);
        assert!(!state.is_dragging());
        assert!(!state.is_hovered());

        // Subsequent ButtonReleased while disabled emits nothing.
        let release_while_disabled = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &disabled_bar,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(moved),
        );
        assert!(release_while_disabled.is_none());

        // Re-enabling later must not commit the aborted drag on release.
        let release_after_reenable = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &enabled_bar,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(moved),
        );
        assert!(release_after_reenable.is_none());
    }

    #[test]
    fn seek_bar_hover_tracking_and_clamping() {
        let bar = SeekBar::new(make_props(false), Msg::Scrub, Msg::Commit);
        let mut state = SeekBarState::default();
        let bounds = Rectangle {
            x: 20.0,
            y: 80.0,
            width: 214.0,
            height: 20.0,
        };

        let inside = Point::new(77.0, 90.0);
        let hover_action = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &bar,
            &mut state,
            &Event::Mouse(mouse::Event::CursorMoved { position: inside }),
            bounds,
            mouse::Cursor::Available(inside),
        )
        .expect("hover entry should redraw");
        let (msg, redraw, _) = hover_action.into_inner();
        assert!(msg.is_none());
        assert_eq!(redraw, window::RedrawRequest::NextFrame);
        assert!(state.is_hovered());

        let leave_action = <SeekBar<'_, Msg> as canvas::Program<Msg>>::update(
            &bar,
            &mut state,
            &Event::Mouse(mouse::Event::CursorLeft),
            bounds,
            mouse::Cursor::Unavailable,
        )
        .expect("cursor leave should redraw");
        let (msg, _, _) = leave_action.into_inner();
        assert!(msg.is_none());
        assert!(!state.is_hovered());

        // Tooltip stays clamped inside horizontal bounds and below top of window.
        let left_pill = tooltip_layout(0.0, 10.0, bounds, "0:00");
        assert!(left_pill.x >= 0.0);
        let right_pill = tooltip_layout(bounds.width, 10.0, bounds, "1:23:45");
        assert!(right_pill.x + right_pill.width <= bounds.width + 0.01);

        let top_edge_bounds = Rectangle {
            x: 0.0,
            y: 4.0,
            width: 200.0,
            height: 20.0,
        };
        let top_pill = tooltip_layout(100.0, 10.0, top_edge_bounds, "1:05");
        assert!(top_edge_bounds.y + top_pill.y >= 2.0 - 1e-4);
    }

    #[test]
    fn loop_span_normalization_handles_order_and_single_marker() {
        assert_eq!(
            normalized_loop_span(Some(90.0), Some(30.0), 180.0),
            LoopVisual::Span(30.0 / 180.0, 90.0 / 180.0)
        );
        assert_eq!(
            normalized_loop_span(Some(45.0), None, 180.0),
            LoopVisual::SingleMarker(0.25)
        );
        assert_eq!(
            normalized_loop_span(Some(f64::NAN), None, 180.0),
            LoopVisual::None
        );
        assert_eq!(
            normalized_loop_span(Some(10.0), Some(20.0), 0.0),
            LoopVisual::None
        );
    }

    #[test]
    fn control_styles_and_widget_builders_cover_dark_and_light_palettes() {
        for dark in [true, false] {
            let p = Palette::build(crate::theme::Seed::DEFAULT, dark);
            let theme = p.iced_theme();

            // Slider style: 4px rail, `ink` fill at rest -> `accent` on hover/drag,
            // 12px circular white handle expanding smoothly on hover/drag, fixed when disabled.
            let enabled_slider = slider_style(p, false);
            let disabled_slider = slider_style(p, true);
            let active = enabled_slider(&theme, slider::Status::Active);
            let hovered = enabled_slider(&theme, slider::Status::Hovered);
            let dragged = enabled_slider(&theme, slider::Status::Dragged);
            let dis = disabled_slider(&theme, slider::Status::Hovered);
            assert!((active.rail.width - 4.0).abs() < 1e-5);
            assert_eq!(active.rail.backgrounds.0, Background::Color(p.ink));
            assert_eq!(
                active.rail.backgrounds.1,
                Background::Color(p.ink.scale_alpha(0.16))
            );
            assert_eq!(hovered.rail.backgrounds.0, Background::Color(p.accent));
            assert_eq!(dragged.rail.backgrounds.0, Background::Color(p.accent));
            assert_eq!(active.handle.background, Background::Color(Color::WHITE));
            if dark {
                assert!(active.handle.border_width.abs() < 1e-5);
            }
            assert_eq!(
                active.handle.shape,
                slider::HandleShape::Circle { radius: 6.0 }
            );
            assert_eq!(
                hovered.handle.shape,
                slider::HandleShape::Circle { radius: 7.0 }
            );
            assert_eq!(
                dragged.handle.shape,
                slider::HandleShape::Circle { radius: 7.5 }
            );
            assert_eq!(
                dis.handle.shape,
                slider::HandleShape::Circle { radius: 6.0 }
            );

            // SeekBar A–B loop colors: `palette.accent @ 0.32` band + crisp accent ticks.
            let (loop_band, loop_tick) = loop_colors(p, false);
            assert_eq!(loop_band, p.accent.scale_alpha(0.32));
            assert_eq!(loop_tick, p.accent);

            // Toggler style: borderless 24px pill, `ink @ 0.16` off, `accent` on.
            let t_style = toggler_style(p);
            let on = t_style(&theme, toggler::Status::Active { is_toggled: true });
            let on_hover = t_style(&theme, toggler::Status::Hovered { is_toggled: true });
            let off = t_style(&theme, toggler::Status::Active { is_toggled: false });
            let off_hover = t_style(&theme, toggler::Status::Hovered { is_toggled: false });
            let off_dis = t_style(&theme, toggler::Status::Disabled { is_toggled: false });
            assert_eq!(on.background, Background::Color(p.accent));
            assert_eq!(on.foreground, Background::Color(p.on_accent));
            assert!(on.background_border_width.abs() < 1e-5);
            assert_eq!(on_hover.background, Background::Color(p.accent_hover));
            assert_eq!(off.background, Background::Color(p.ink.scale_alpha(0.16)));
            assert_eq!(off.foreground, Background::Color(Color::WHITE));
            assert!(off.background_border_width.abs() < 1e-5);
            assert!(off_hover.background_border_width.abs() < 1e-5);
            assert!(off_dis.background_border_width.abs() < 1e-5);

            // Icon button style: completely borderless and transparent at rest (even when active).
            let ghost_icon = icon_button_style(p, false);
            let active_icon = icon_button_style(p, true);
            let ghost_rest = ghost_icon(&theme, button::Status::Active);
            let ghost_hover = ghost_icon(&theme, button::Status::Hovered);
            let ghost_press = ghost_icon(&theme, button::Status::Pressed);
            let ghost_dis = ghost_icon(&theme, button::Status::Disabled);
            assert_eq!(ghost_rest.background, None);
            assert_eq!(ghost_rest.text_color, p.ink2);
            assert!(ghost_rest.border.width.abs() < 1e-5);
            assert_eq!(
                ghost_hover.background,
                Some(Background::Color(p.ink.scale_alpha(0.09)))
            );
            assert_eq!(ghost_hover.text_color, p.ink);
            assert!(ghost_hover.border.width.abs() < 1e-5);
            assert_eq!(
                ghost_press.background,
                Some(Background::Color(p.ink.scale_alpha(0.15)))
            );
            assert!(ghost_press.border.width.abs() < 1e-5);
            assert_eq!(ghost_dis.background, None);
            assert_eq!(ghost_dis.text_color, p.ink2.scale_alpha(0.32));

            let act_rest = active_icon(&theme, button::Status::Active);
            let act_hover = active_icon(&theme, button::Status::Hovered);
            let act_press = active_icon(&theme, button::Status::Pressed);
            let act_dis = active_icon(&theme, button::Status::Disabled);
            assert_eq!(act_rest.background, None);
            assert_eq!(act_rest.text_color, p.accent);
            assert!(act_rest.border.width.abs() < 1e-5);
            assert_eq!(
                act_hover.background,
                Some(Background::Color(p.ink.scale_alpha(0.09)))
            );
            assert_eq!(act_hover.text_color, p.accent);
            assert!(act_hover.border.width.abs() < 1e-5);
            assert_eq!(
                act_press.background,
                Some(Background::Color(p.ink.scale_alpha(0.15)))
            );
            assert_eq!(act_press.text_color, p.accent);
            assert!(act_press.border.width.abs() < 1e-5);
            assert_eq!(act_dis.background, None);
            assert_eq!(act_dis.text_color, p.accent.scale_alpha(0.32));

            // Play disc style: bold accent disc, zero border, soft elevation shadow.
            let disc = play_disc_style(p);
            let disc_rest = disc(&theme, button::Status::Active);
            let disc_hover = disc(&theme, button::Status::Hovered);
            assert_eq!(disc_rest.background, Some(Background::Color(p.accent)));
            assert_eq!(disc_rest.text_color, p.on_accent);
            assert!(disc_rest.border.width.abs() < 1e-5);
            assert!(disc_rest.shadow.offset.x.abs() < 1e-5);
            assert!((disc_rest.shadow.offset.y - 8.0).abs() < 1e-5);
            assert!((disc_rest.shadow.blur_radius - 22.0).abs() < 1e-5);
            assert!((disc_rest.shadow.color.a - 0.35).abs() < 1e-5);
            assert_eq!(
                disc_hover.background,
                Some(Background::Color(p.accent_hover))
            );
            assert!(disc_hover.border.width.abs() < 1e-5);

            // Dock play button style: crisp `palette.ink` disc with `palette.well` icon, zero border.
            let dock_disc = dock_play_style(p);
            let dock_rest = dock_disc(&theme, button::Status::Active);
            let dock_dis = dock_disc(&theme, button::Status::Disabled);
            assert_eq!(dock_rest.background, Some(Background::Color(p.ink)));
            assert_eq!(dock_rest.text_color, p.well);
            assert!(dock_rest.border.width.abs() < 1e-5);
            assert_eq!(
                dock_dis.background,
                Some(Background::Color(p.ink.scale_alpha(0.32)))
            );
            assert!(dock_dis.border.width.abs() < 1e-5);

            // Keybind recording outline uses accent color
            let rec = keybind_badge_style(p, true, false)(&theme, button::Status::Active);
            assert_eq!(rec.border.color, p.accent);
            assert!((rec.border.width - 1.5).abs() < 1e-5);

            // Smoke-construct all public elements
            let _s1: Element<'_, Msg> = styled_slider(
                0.0..=1.0,
                0.5,
                0.01,
                false,
                p,
                Msg::Slide,
                Some(Msg::SlideRelease),
            );
            let _s2: Element<'_, Msg> = styled_slider(
                0.0..=1.0,
                0.5,
                0.01,
                true,
                p,
                Msg::Slide,
                Some(Msg::SlideRelease),
            );
            let _sb: Element<'_, Msg> = seek_bar(make_props(false), Msg::Scrub, Msg::Commit);
            let _t1: Element<'_, Msg> = toggle_switch(true, false, p, Msg::Toggle);
            let _t2: Element<'_, NonCloneMsg> = toggle_switch(false, true, p, NonCloneMsg::Toggled);
            let _ib: Element<'_, Msg> = icon_button(
                icons::heart(16.0, p.ink).into(),
                32.0,
                true,
                p,
                Some(Msg::Press),
            );
            let _pb1: Element<'_, Msg> = play_disc_button(false, 40.0, p, Some(Msg::Press));
            let _pb2: Element<'_, Msg> = play_disc_button(true, 40.0, p, None);
            let _dpb1: Element<'_, Msg> = dock_play_button(false, 40.0, p, Some(Msg::Press));
            let _dpb2: Element<'_, Msg> = dock_play_button(true, 40.0, p, None);
            let _kb1: Element<'_, Msg> = keybind_chip(
                "Play / Pause",
                Some("Ctrl+Alt+P"),
                false,
                p,
                Msg::Record,
                Msg::Clear,
            );
            let _kb2: Element<'_, Msg> =
                keybind_chip("Next Track", None, true, p, Msg::Record, Msg::Clear);
        }
    }

    #[test]
    fn format_keybind_produces_canonical_shortcuts_and_ignores_bare_modifiers() {
        assert_eq!(
            format_keybind(
                &Key::Character("p".into()),
                Modifiers::CTRL | Modifiers::ALT
            ),
            Some("Ctrl+Alt+P".to_string())
        );
        assert_eq!(
            format_keybind(
                &Key::Named(Named::ArrowRight),
                Modifiers::LOGO | Modifiers::SHIFT
            ),
            Some("Super+Shift+Right".to_string())
        );
        assert_eq!(
            format_keybind(&Key::Named(Named::MediaPlayPause), Modifiers::NONE),
            Some("MediaPlayPause".to_string())
        );
        assert_eq!(
            format_keybind(&Key::Named(Named::F5), Modifiers::CTRL),
            Some("Ctrl+F5".to_string())
        );
        assert_eq!(
            format_keybind(&Key::Named(Named::Shift), Modifiers::SHIFT),
            None
        );
        assert_eq!(
            format_keybind(&Key::Named(Named::Escape), Modifiers::NONE),
            None
        );
        assert_eq!(format_keybind(&Key::Unidentified, Modifiers::CTRL), None);
    }
}

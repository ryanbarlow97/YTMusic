//! Interactive precision controls for `ytmusic-ui`:
//!
//! - [`styled_slider`]: Precision custom slider widget matching `Slider.vue`:
//!   seamless 4px→6px rounded track (`palette.ink @ 0.18` unfilled, `palette.ink`
//!   filled at rest transitioning to `palette.accent` on hover/drag), handle
//!   completely hidden at rest and revealed as a crisp 12px circular white knob
//!   with soft drop shadow only on hover/drag, zero layout shift, and a dimmed,
//!   strictly inert disabled mode.
//! - [`SeekBar`] / [`seek_bar`]: Precision `iced::widget::canvas` scrubbing bar
//!   matching `SeekBar.vue` + `Slider.vue`: 4px→6px hover track expansion (zero
//!   outer layout shift), hover-only 13px white circular knob, A–B loop overlay
//!   band with neatly flush 2px tick markers (`track_h + 3px`), floating hover
//!   preview timestamp pill, and immediate mid-drag disable abort.
//! - [`toggle_switch`]: Borderless `44×26` pill toggle switch matching
//!   `Toggle.vue` (`3px` padding, `20×20` circular knob, `18px` travel,
//!   `palette.ink @ 0.24`→`palette.accent` track, `palette.ink`→`palette.on_accent`
//!   knob with whisper drop shadow, zero outer or knob border, `0.96` active
//!   press compression, and `0.4` opacity disabled state).
//! - [`icon_button`]: Borderless circular ghost icon button matching
//!   `tokens.css` `.icon-button` (`36px` default, transparent rest state,
//!   `palette.ink @ 0.09` hover, `palette.ink @ 0.15` press, `palette.accent`
//!   when active, zero rings or borders).
//! - [`solid_play_glyph`], [`solid_pause_glyph`], [`solid_skip_prev_glyph`],
//!   [`solid_skip_next_glyph`]: Pure-Iced `canvas::Program` solid filled vector
//!   transport glyphs (`▶ ⏸ ⏮ ⏭`) matching Electron's Phosphor `weight="fill"`
//!   icons.
//! - [`play_disc_button`]: Bold circular accent play/pause button matching
//!   `tokens.css` `.play-disc` (`58px` default, `palette.accent` fill,
//!   `palette.on_accent` icon, soft `0 10px 26px rgba(0,0,0,0.35)` elevation
//!   shadow) using [`solid_play_glyph`] and [`solid_pause_glyph`].
//! - [`dock_play_button`]: Crisp `palette.ink` circular play/pause button
//!   matching `PlayerDock.vue` `.play` (`38px` default, `palette.well` icon,
//!   optical play alignment, `--press` disabled disc) using [`solid_play_glyph`]
//!   and [`solid_pause_glyph`] for transport docks, stage controls, and
//!   miniplayer.
//! - [`keybind_chip`] & [`format_keybind`]: Settings shortcut row matching
//!   `KeybindInput.vue` (borderless `10px`-radius `palette.ink @ 0.09` field with
//!   split `<kbd>` keycap pills, `palette.accent` tint + `2px` outline while
//!   recording, and aligned `36px` clear icon button).

use std::ops::RangeInclusive;

use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout};
use iced::alignment;
use iced::border;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::mouse;
use iced::touch;
use iced::widget::{Row, button, canvas, container, slider, space, text};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Length, Padding, Pixels, Point,
    Rectangle, Renderer, Shadow, Size, Theme, Vector,
};
use ytmusic_core::clock;

use crate::icons;
use crate::theme::{FONT_MEDIUM, FONT_REGULAR, FONT_SEMIBOLD, Palette};

/// Fixed outer height for [`styled_slider`] matching `Slider.vue` (`20px`) so
/// track and thumb hover/drag growth never shifts surrounding layouts.
const SLIDER_HEIGHT: f32 = 20.0;

/// Track thickness of [`styled_slider`] at rest (`4px`).
const SLIDER_RAIL_REST_HEIGHT: f32 = 4.0;

/// Track thickness of [`styled_slider`] while hovered or dragged (`6px`).
const SLIDER_RAIL_ACTIVE_HEIGHT: f32 = 6.0;

/// Pill dimensions for [`toggle_switch`] matching `Toggle.vue` (`44×26`, `3px`
/// padding, `20×20` circular knob, `18px` travel).
const TOGGLE_WIDTH: f32 = 44.0;
const TOGGLE_HEIGHT: f32 = 26.0;
const TOGGLE_PADDING: f32 = 3.0;

/// Default fallback height for [`seek_bar`] when `SeekBarProps::height` is
/// non-positive or non-finite.
const DEFAULT_SEEK_BAR_HEIGHT: f32 = 20.0;

/// Horizontal inset at both ends of [`SeekBar`] so the circular knob never
/// clips at `0%` or `100%`.
const SEEK_TRACK_INSET: f32 = 7.0;

/// Default dimensions for [`keybind_chip`] field matching `KeybindInput.vue`
/// and `tokens.css` `.field`.
const KEYBIND_FIELD_WIDTH: f32 = 216.0;
const KEYBIND_FIELD_HEIGHT: f32 = 38.0;
const KEYBIND_FIELD_RADIUS: f32 = 10.0;

// ---------------------------------------------------------------------------
// 1. styled_slider
// ---------------------------------------------------------------------------

/// Precision minimal slider matching `Slider.vue`:
///
/// - Seamless `4px` rounded track (`palette.ink @ 0.18` unfilled, `palette.ink`
///   filled) expanding to `6px` with `palette.accent` fill on hover/drag inside
///   fixed `20px` height bounds (zero layout shift).
/// - Handle strictly hidden at rest and when disabled (`radius: 0.0`,
///   `Color::TRANSPARENT`), revealed as a crisp `12px` circular white handle
///   with soft drop shadow only on `Hovered` / `Dragged`.
/// - Strictly inert disabled mode that never emits `on_change` or `on_release`.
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

    PrecisionSlider {
        lo,
        hi,
        value: safe_value,
        step: safe_step,
        disabled,
        palette,
        on_change: Box::new(on_change),
        on_release: (!disabled).then_some(on_release).flatten(),
    }
    .into()
}

fn slider_style(
    palette: Palette,
    disabled: bool,
) -> impl Fn(&Theme, slider::Status) -> slider::Style {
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
                    width: SLIDER_RAIL_REST_HEIGHT,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: (SLIDER_RAIL_REST_HEIGHT * 0.5).into(),
                    },
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 0.0 },
                    background: Color::TRANSPARENT.into(),
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                },
            };
        }

        match status {
            slider::Status::Active => slider::Style {
                rail: slider::Rail {
                    backgrounds: (palette.ink.into(), palette.ink.scale_alpha(0.18).into()),
                    width: SLIDER_RAIL_REST_HEIGHT,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: (SLIDER_RAIL_REST_HEIGHT * 0.5).into(),
                    },
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 0.0 },
                    background: Color::TRANSPARENT.into(),
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                },
            },
            slider::Status::Hovered => slider::Style {
                rail: slider::Rail {
                    backgrounds: (palette.accent.into(), palette.ink.scale_alpha(0.22).into()),
                    width: SLIDER_RAIL_ACTIVE_HEIGHT,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: (SLIDER_RAIL_ACTIVE_HEIGHT * 0.5).into(),
                    },
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 6.0 },
                    background: Color::WHITE.into(),
                    border_width: handle_border_width,
                    border_color: handle_border_color,
                },
            },
            slider::Status::Dragged => slider::Style {
                rail: slider::Rail {
                    backgrounds: (palette.accent.into(), palette.ink.scale_alpha(0.22).into()),
                    width: SLIDER_RAIL_ACTIVE_HEIGHT,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: (SLIDER_RAIL_ACTIVE_HEIGHT * 0.5).into(),
                    },
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 6.5 },
                    background: Color::WHITE.into(),
                    border_width: handle_border_width,
                    border_color: handle_border_color,
                },
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct PrecisionSliderState {
    is_dragging: bool,
    is_hovered: bool,
    modifiers: Modifiers,
}

/// Custom single-pass slider widget matching `Slider.vue` with a continuous
/// full-width unfilled track (zero midpoint seam notch when the handle is
/// hidden at rest), hover-only circular white handle with soft drop shadow,
/// and strictly inert disabled handling.
struct PrecisionSlider<'a, M> {
    lo: f32,
    hi: f32,
    value: f32,
    step: f32,
    disabled: bool,
    palette: Palette,
    on_change: Box<dyn Fn(f32) -> M + 'a>,
    on_release: Option<M>,
}

impl<M> PrecisionSlider<'_, M> {
    fn locate(&self, cursor_x: f32, bounds: Rectangle) -> f32 {
        slider_locate(cursor_x, bounds, self.lo, self.hi, self.step)
    }

    fn stepped(&self, delta_steps: f64) -> f32 {
        slider_stepped(self.value, delta_steps, self.lo, self.hi, self.step)
    }

    fn publish_if_changed(&mut self, new_value: f32, shell: &mut Shell<'_, M>) {
        if (self.value - new_value).abs() > f32::EPSILON {
            shell.publish((self.on_change)(new_value));
            self.value = new_value;
        }
    }
}

fn slider_locate(cursor_x: f32, bounds: Rectangle, lo: f32, hi: f32, step: f32) -> f32 {
    if bounds.width <= 0.0 || hi <= lo {
        return lo;
    }
    if cursor_x <= bounds.x {
        lo
    } else if cursor_x >= bounds.x + bounds.width {
        hi
    } else {
        let percent = f64::from(cursor_x - bounds.x) / f64::from(bounds.width);
        let start = f64::from(lo);
        let end = f64::from(hi);
        let step_f = f64::from(step);
        let steps = (percent * (end - start) / step_f).round();
        (steps * step_f + start).clamp(start, end) as f32
    }
}

fn slider_stepped(value: f32, delta_steps: f64, lo: f32, hi: f32, step: f32) -> f32 {
    if hi <= lo {
        return lo;
    }
    let start = f64::from(lo);
    let end = f64::from(hi);
    let step_f = f64::from(step);
    let current_steps = ((f64::from(value) - start) / step_f).round();
    ((current_steps + delta_steps) * step_f + start).clamp(start, end) as f32
}

impl<M: Clone> Widget<M, Theme, Renderer> for PrecisionSlider<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PrecisionSliderState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PrecisionSliderState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(SLIDER_HEIGHT))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(SLIDER_HEIGHT))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<PrecisionSliderState>();

        if self.disabled {
            if state.is_dragging || state.is_hovered {
                state.is_dragging = false;
                state.is_hovered = false;
                shell.request_redraw();
            }
            return;
        }

        let bounds = layout.bounds();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_over(bounds) {
                    state.is_dragging = true;
                    state.is_hovered = true;
                    let next = self.locate(pos.x, bounds);
                    self.publish_if_changed(next, shell);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    state.is_dragging = true;
                    state.is_hovered = true;
                    let next = self.locate(position.x, bounds);
                    self.publish_if_changed(next, shell);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state.is_dragging {
                    let pos = cursor.land().position().unwrap_or(*position);
                    state.is_hovered = cursor.is_over(bounds);
                    let next = self.locate(pos.x, bounds);
                    self.publish_if_changed(next, shell);
                    shell.capture_event();
                    shell.request_redraw();
                } else {
                    let hovered = cursor.is_over(bounds);
                    if hovered != state.is_hovered {
                        state.is_hovered = hovered;
                        shell.request_redraw();
                    }
                }
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                if state.is_dragging {
                    let next = self.locate(position.x, bounds);
                    self.publish_if_changed(next, shell);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.is_dragging {
                    state.is_dragging = false;
                    state.is_hovered = cursor.is_over(bounds);
                    if let Some(release) = self.on_release.clone() {
                        shell.publish(release);
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => {
                if state.is_dragging {
                    state.is_dragging = false;
                    state.is_hovered = false;
                    if let Some(release) = self.on_release.clone() {
                        shell.publish(release);
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if !state.is_dragging && state.is_hovered {
                    state.is_hovered = false;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if state.modifiers.control() && cursor.is_over(bounds) =>
            {
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. } => {
                        *y
                    }
                };
                if y != 0.0 {
                    let next = self.stepped(if y > 0.0 { 1.0 } else { -1.0 });
                    self.publish_if_changed(next, shell);
                    if let Some(release) = self.on_release.clone() {
                        shell.publish(release);
                    }
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) if cursor.is_over(bounds) => {
                let delta_steps = match key.as_ref() {
                    Key::Named(Named::ArrowUp | Named::ArrowRight) => Some(1.0),
                    Key::Named(Named::ArrowDown | Named::ArrowLeft) => Some(-1.0),
                    _ => None,
                };
                if let Some(delta) = delta_steps {
                    let next = self.stepped(delta);
                    self.publish_if_changed(next, shell);
                    if let Some(release) = self.on_release.clone() {
                        shell.publish(release);
                    }
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<PrecisionSliderState>();
        let status = if self.disabled {
            slider::Status::Active
        } else if state.is_dragging {
            slider::Status::Dragged
        } else if state.is_hovered || cursor.is_over(bounds) {
            slider::Status::Hovered
        } else {
            slider::Status::Active
        };

        let style = slider_style(self.palette, self.disabled)(theme, status);
        let rail_h = style.rail.width;
        let rail_y = bounds.y + (bounds.height - rail_h) * 0.5;

        // 1. Continuous full-width unfilled track (zero seam notch at the fill edge).
        if bounds.width > 0.5 {
            let track_radius = (rail_h * 0.5).min(bounds.width * 0.5).max(0.0);
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x,
                        y: rail_y,
                        width: bounds.width,
                        height: rail_h,
                    },
                    border: Border {
                        color: style.rail.border.color,
                        width: style.rail.border.width,
                        radius: track_radius.into(),
                    },
                    ..renderer::Quad::default()
                },
                style.rail.backgrounds.1,
            );
        }

        // 2. Filled value portion overlaid cleanly on the track.
        let ratio = if self.hi > self.lo {
            ((self.value - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill_w = ratio * bounds.width;
        if fill_w > 0.5 {
            let fill_radius = (rail_h * 0.5).min(fill_w * 0.5).max(0.0);
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x,
                        y: rail_y,
                        width: fill_w,
                        height: rail_h,
                    },
                    border: Border {
                        color: style.rail.border.color,
                        width: style.rail.border.width,
                        radius: fill_radius.into(),
                    },
                    ..renderer::Quad::default()
                },
                style.rail.backgrounds.0,
            );
        }

        // 3. Crisp circular white handle revealed ONLY on hover/drag (`radius > 0`).
        if let slider::HandleShape::Circle { radius } = style.handle.shape
            && radius > 0.0
        {
            let diameter = radius * 2.0;
            let knob_cx = if bounds.width > diameter {
                (bounds.x + ratio * bounds.width)
                    .clamp(bounds.x + radius, bounds.x + bounds.width - radius)
            } else {
                bounds.center_x()
            };
            let knob_cy = bounds.center_y();

            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: knob_cx - radius,
                        y: knob_cy - radius,
                        width: diameter,
                        height: diameter,
                    },
                    border: Border {
                        color: style.handle.border_color,
                        width: style.handle.border_width,
                        radius: radius.into(),
                    },
                    shadow: Shadow {
                        color: Color::from_rgba(
                            0.0,
                            0.0,
                            0.0,
                            if self.palette.dark { 0.38 } else { 0.22 },
                        ),
                        offset: Vector::new(0.0, 2.0),
                        blur_radius: 6.0,
                    },
                    snap: false,
                },
                style.handle.background,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<PrecisionSliderState>();

        if self.disabled {
            if cursor.is_over(layout.bounds()) {
                mouse::Interaction::NotAllowed
            } else {
                mouse::Interaction::None
            }
        } else if state.is_dragging {
            if cfg!(target_os = "windows") {
                mouse::Interaction::Pointer
            } else {
                mouse::Interaction::Grabbing
            }
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, M: Clone + 'a> From<PrecisionSlider<'a, M>> for Element<'a, M> {
    fn from(slider: PrecisionSlider<'a, M>) -> Self {
        Self::new(slider)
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
/// - Renders a minimal 4px track (`palette.ink @ 0.18` rail, crisp `palette.ink`
///   progress fill) that expands to 6px and shifts to `palette.accent` on
///   hover/drag inside fixed `props.height` bounds (zero outer layout shift).
/// - Keeps the scrub thumb cleanly hidden at rest, revealing a crisp 13px white
///   circular knob only on hover or drag.
/// - Highlights active `loop_a..loop_b` spans with a subtle `palette.accent @ 0.32`
///   overlay band and neatly flush 2px vertical A/B tick markers (`track_h + 3px`).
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

        // 1. Base unfilled track (`4px` rest -> `6px` hover/drag, `ink @ 0.18` rest).
        let base_track_color = if self.props.disabled {
            p.ink.scale_alpha(0.10)
        } else if active_visual {
            p.ink.scale_alpha(0.20)
        } else {
            p.ink.scale_alpha(0.18)
        };
        if track_width > 0.5 {
            let safe_track_radius = border::Radius::from((track_h * 0.5).min(track_width * 0.5));
            let bg_path = canvas::Path::rounded_rectangle(
                Point::new(track_left, track_y),
                Size::new(track_width, track_h),
                safe_track_radius,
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
            let fill_radius = border::Radius::from((track_h * 0.5).min(fill_w * 0.5));
            let fill_path = canvas::Path::rounded_rectangle(
                Point::new(track_left, track_y),
                Size::new(fill_w, track_h),
                fill_radius,
            );
            frame.fill(&fill_path, fill_color);
        }

        // 3. A–B loop span overlay band (`palette.accent @ 0.32`) and neatly flush 2px A/B ticks.
        if self.has_valid_duration() {
            let (band_color, marker_color) = loop_colors(p, self.props.disabled);
            let tick_h = (track_h + 3.0).min((bounds.height - 2.0).max(track_h));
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
                        let span_radius = border::Radius::from((track_h * 0.5).min(span_w * 0.5));
                        let band_path = canvas::Path::rounded_rectangle(
                            Point::new(ax, track_y),
                            Size::new(span_w, track_h),
                            span_radius,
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
            if !p.dark {
                frame.stroke(
                    &knob,
                    canvas::Stroke::default()
                        .with_width(0.75)
                        .with_color(p.ink.scale_alpha(0.16)),
                );
            }
        }

        // 5. Floating borderless hover preview timestamp pill (`Slider.vue` `.tip`).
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
                size: Pixels(12.0),
                font: FONT_SEMIBOLD,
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
    let pill_w = (label.len() as f32 * 7.2 + 16.0).max(42.0);
    let pill_h = 22.0;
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

/// Borderless `44×26` pill toggle switch matching `Toggle.vue`:
///
/// - `44×26` pill (`13px` radius, `3px` padding, ZERO outer border) with
///   `palette.ink @ 0.24` off track (`0.32` hover) and `palette.accent` on
///   track (`mix(accent, ink, 0.12)` hover).
/// - Smooth borderless `20×20` circular knob (`18px` travel) with whisper drop
///   shadow in `palette.ink` when off and `palette.on_accent` when on.
/// - Subtle `0.96` active press compression and `0.40` opacity inert disabled
///   mode matching `Toggle.vue` across Dark and Light palettes.
pub fn toggle_switch<'a, M: 'a>(
    value: bool,
    disabled: bool,
    palette: Palette,
    on_toggle: impl Fn(bool) -> M + 'a,
) -> Element<'a, M> {
    ToggleSwitch {
        value,
        disabled,
        palette,
        on_toggle: (!disabled).then(|| Box::new(on_toggle) as Box<dyn Fn(bool) -> M + 'a>),
    }
    .into()
}

#[derive(Debug, Clone, Copy, Default)]
struct ToggleSwitchState {
    hovered: bool,
    pressed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ToggleColors {
    track: Color,
    knob: Color,
    shadow: Shadow,
}

fn toggle_switch_colors(
    palette: Palette,
    is_toggled: bool,
    hovered: bool,
    disabled: bool,
) -> ToggleColors {
    let shadow = if disabled {
        Shadow::default()
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.16 } else { 0.12 }),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        }
    };

    if is_toggled {
        if disabled {
            ToggleColors {
                track: palette.accent.scale_alpha(0.40),
                knob: palette.on_accent.scale_alpha(0.40),
                shadow,
            }
        } else {
            let track = if hovered {
                mix_color(palette.accent, palette.ink, 0.12)
            } else {
                palette.accent
            };
            ToggleColors {
                track,
                knob: palette.on_accent,
                shadow,
            }
        }
    } else if disabled {
        ToggleColors {
            track: palette.ink.scale_alpha(0.24 * 0.40),
            knob: palette.ink.scale_alpha(0.40),
            shadow,
        }
    } else {
        let track = if hovered {
            palette.ink.scale_alpha(0.32)
        } else {
            palette.ink.scale_alpha(0.24)
        };
        ToggleColors {
            track,
            knob: palette.ink,
            shadow,
        }
    }
}

struct ToggleSwitch<'a, M> {
    value: bool,
    disabled: bool,
    palette: Palette,
    on_toggle: Option<Box<dyn Fn(bool) -> M + 'a>>,
}

impl<M> Widget<M, Theme, Renderer> for ToggleSwitch<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ToggleSwitchState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ToggleSwitchState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(TOGGLE_WIDTH), Length::Fixed(TOGGLE_HEIGHT))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(
            limits,
            Length::Fixed(TOGGLE_WIDTH),
            Length::Fixed(TOGGLE_HEIGHT),
        )
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<ToggleSwitchState>();

        if self.disabled || self.on_toggle.is_none() {
            if state.hovered || state.pressed {
                state.hovered = false;
                state.pressed = false;
                shell.request_redraw();
            }
            return;
        }

        let bounds = layout.bounds();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if cursor.is_over(bounds) {
                    state.pressed = true;
                    state.hovered = true;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.pressed {
                    state.pressed = false;
                    let over = cursor.is_over(bounds);
                    state.hovered = over;
                    if over && let Some(on_toggle) = &self.on_toggle {
                        shell.publish(on_toggle(!self.value));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    state.pressed = true;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Touch(touch::Event::FingerLifted { position, .. }) => {
                if state.pressed {
                    state.pressed = false;
                    if bounds.contains(*position)
                        && let Some(on_toggle) = &self.on_toggle
                    {
                        shell.publish(on_toggle(!self.value));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                if state.pressed {
                    state.pressed = false;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = cursor.is_over(bounds);
                if hovered != state.hovered {
                    state.hovered = hovered;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) if state.hovered => {
                state.hovered = false;
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<ToggleSwitchState>();
        let hovered = !self.disabled && (state.hovered || cursor.is_over(bounds));
        let pressed = !self.disabled && state.pressed;
        let colors = toggle_switch_colors(self.palette, self.value, hovered, self.disabled);

        // Subtle `0.96` active compression matching `Toggle.vue` `:active:not(:disabled)`.
        let scale = if pressed { 0.96 } else { 1.0 };
        let track_w = bounds.width * scale;
        let track_h = bounds.height * scale;
        let track_x = bounds.center_x() - track_w * 0.5;
        let track_y = bounds.center_y() - track_h * 0.5;
        let track_radius = track_h * 0.5;

        // 1. Borderless pill track (zero outer border or ring).
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: track_x,
                    y: track_y,
                    width: track_w,
                    height: track_h,
                },
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: track_radius.into(),
                },
                shadow: Shadow::default(),
                snap: !pressed,
            },
            colors.track,
        );

        // 2. Smooth borderless `20×20` circular knob (`3px` padding -> `18px` travel).
        let pad = TOGGLE_PADDING * scale;
        let knob_size = (track_h - 2.0 * pad).max(4.0);
        let knob_x = if self.value {
            track_x + track_w - pad - knob_size
        } else {
            track_x + pad
        };
        let knob_y = track_y + pad;

        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: knob_x,
                    y: knob_y,
                    width: knob_size,
                    height: knob_size,
                },
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: (knob_size * 0.5).into(),
                },
                shadow: colors.shadow,
                snap: false,
            },
            colors.knob,
        );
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
            if self.disabled || self.on_toggle.is_none() {
                mouse::Interaction::NotAllowed
            } else {
                mouse::Interaction::Pointer
            }
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, M: 'a> From<ToggleSwitch<'a, M>> for Element<'a, M> {
    fn from(toggle: ToggleSwitch<'a, M>) -> Self {
        Self::new(toggle)
    }
}

// ---------------------------------------------------------------------------
// 4. icon_button
// ---------------------------------------------------------------------------

/// Borderless circular ghost icon button matching `tokens.css` `.icon-button`
/// (`36px` fallback, full pill radius) with completely transparent rest state,
/// subtle `palette.ink @ 0.09` hover / `0.15` press washes, pure
/// `palette.accent` coloring when `active` (zero circles or borders), and
/// dimmed `0.32` transparent disabled appearance when `on_press.is_none()`.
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
        36.0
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
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: if active { palette.accent } else { palette.ink },
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: if active { palette.accent } else { palette.ink },
                border,
                shadow: Shadow::default(),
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
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// 5. Solid Filled Vector Transport Glyphs (`▶ ⏸ ⏮ ⏭`)
// ---------------------------------------------------------------------------

/// Optically centered (`+0.07 * size` x-offset) crisp rounded-corner solid
/// filled right-pointing Play triangle (`▶`) matching Phosphor `weight="fill"`.
pub fn solid_play_glyph<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    solid_transport_glyph(SolidTransportGlyphKind::Play, size, color)
}

/// Two crisp rounded vertical solid filled Pause bars (`⏸`) matching Phosphor
/// `weight="fill"`.
pub fn solid_pause_glyph<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    solid_transport_glyph(SolidTransportGlyphKind::Pause, size, color)
}

/// Crisp solid vertical bar + solid left-pointing rounded triangle (`⏮`)
/// matching Phosphor `PhSkipBack` `weight="fill"`.
pub fn solid_skip_prev_glyph<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    solid_transport_glyph(SolidTransportGlyphKind::SkipPrev, size, color)
}

/// Crisp solid right-pointing rounded triangle + solid vertical bar (`⏭`)
/// matching Phosphor `PhSkipForward` `weight="fill"`.
pub fn solid_skip_next_glyph<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    solid_transport_glyph(SolidTransportGlyphKind::SkipNext, size, color)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SolidTransportGlyphKind {
    Play,
    Pause,
    SkipPrev,
    SkipNext,
}

#[derive(Debug, Clone, Copy)]
struct SolidTransportGlyph {
    kind: SolidTransportGlyphKind,
    color: Color,
}

fn sanitize_glyph_size(size: f32) -> f32 {
    if size.is_finite() && size > 0.0 {
        size
    } else {
        18.0
    }
}

fn solid_transport_glyph<'a, M: 'a>(
    kind: SolidTransportGlyphKind,
    size: f32,
    color: Color,
) -> Element<'a, M> {
    let dim = sanitize_glyph_size(size);
    canvas(SolidTransportGlyph { kind, color })
        .width(Length::Fixed(dim))
        .height(Length::Fixed(dim))
        .into()
}

#[derive(Debug, Clone, Copy)]
struct RoundedCorner {
    entry: Point,
    ctrl1: Point,
    ctrl2: Point,
    exit: Point,
}

fn rounded_triangle_corners(vertices: [Point; 3], corner_trim: f32) -> [RoundedCorner; 3] {
    let trim = if corner_trim.is_finite() {
        corner_trim.max(0.0)
    } else {
        0.0
    };

    std::array::from_fn(|i| {
        let prev = vertices[(i + 2) % 3];
        let curr = vertices[i];
        let next = vertices[(i + 1) % 3];

        let in_dx = prev.x - curr.x;
        let in_dy = prev.y - curr.y;
        let in_len = in_dx.hypot(in_dy);

        let out_dx = next.x - curr.x;
        let out_dy = next.y - curr.y;
        let out_len = out_dx.hypot(out_dy);

        if in_len <= 1e-4 || out_len <= 1e-4 || trim <= 1e-4 {
            return RoundedCorner {
                entry: curr,
                ctrl1: curr,
                ctrl2: curr,
                exit: curr,
            };
        }

        let d = trim.min(in_len * 0.45).min(out_len * 0.45);
        let entry = Point::new(curr.x + (in_dx / in_len) * d, curr.y + (in_dy / in_len) * d);
        let exit = Point::new(
            curr.x + (out_dx / out_len) * d,
            curr.y + (out_dy / out_len) * d,
        );

        let k = 2.0_f32 / 3.0_f32;
        let ctrl1 = Point::new(
            entry.x + (curr.x - entry.x) * k,
            entry.y + (curr.y - entry.y) * k,
        );
        let ctrl2 = Point::new(
            exit.x + (curr.x - exit.x) * k,
            exit.y + (curr.y - exit.y) * k,
        );

        RoundedCorner {
            entry,
            ctrl1,
            ctrl2,
            exit,
        }
    })
}

fn rounded_triangle_path(vertices: [Point; 3], corner_trim: f32) -> canvas::Path {
    let corners = rounded_triangle_corners(vertices, corner_trim);
    canvas::Path::new(|b| {
        b.move_to(corners[0].entry);
        for (idx, corner) in corners.iter().enumerate() {
            if idx > 0 {
                b.line_to(corner.entry);
            }
            b.bezier_curve_to(corner.ctrl1, corner.ctrl2, corner.exit);
        }
        b.close();
    })
}

fn play_triangle_vertices(size: Size) -> ([Point; 3], f32) {
    let s = size.width.min(size.height);
    let cx = size.width * 0.5 + 0.07 * s;
    let cy = size.height * 0.5;
    let half_w = 0.34 * s;
    let half_h = 0.40 * s;
    let left_x = cx - half_w;
    let right_x = cx + half_w;
    let vertices = [
        Point::new(left_x, cy - half_h),
        Point::new(right_x, cy),
        Point::new(left_x, cy + half_h),
    ];
    (vertices, 0.10 * s)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RoundedBar {
    origin: Point,
    size: Size,
    radius: f32,
}

#[derive(Debug, Clone, Copy)]
struct SkipGlyphGeometry {
    bar: RoundedBar,
    triangle: [Point; 3],
    corner_trim: f32,
}

fn pause_bar_rects(size: Size) -> [RoundedBar; 2] {
    let s = size.width.min(size.height);
    let cx = size.width * 0.5;
    let cy = size.height * 0.5;
    let bar_w = 0.24 * s;
    let bar_h = 0.66 * s;
    let gap = 0.18 * s;
    let total_w = bar_w * 2.0 + gap;
    let left_x = cx - total_w * 0.5;
    let right_x = left_x + bar_w + gap;
    let top_y = cy - bar_h * 0.5;
    let radius = bar_w * 0.28;
    let bar_size = Size::new(bar_w, bar_h);
    [
        RoundedBar {
            origin: Point::new(left_x, top_y),
            size: bar_size,
            radius,
        },
        RoundedBar {
            origin: Point::new(right_x, top_y),
            size: bar_size,
            radius,
        },
    ]
}

fn skip_glyph_geometry(size: Size, forward: bool) -> SkipGlyphGeometry {
    let s = size.width.min(size.height);
    let cx = size.width * 0.5;
    let cy = size.height * 0.5;
    let span_half = 0.33 * s;
    let bar_w = 0.13 * s;
    let bar_h = 0.66 * s;
    let bar_y = cy - bar_h * 0.5;
    let bar_radius = bar_w * 0.45;
    let tri_half_h = 0.365 * s;
    let corner_trim = 0.09 * s;
    let left_edge = cx - span_half;
    let right_edge = cx + span_half;

    if forward {
        let bar_x = right_edge - bar_w;
        let tip_x = bar_x + 0.02 * s;
        SkipGlyphGeometry {
            bar: RoundedBar {
                origin: Point::new(bar_x, bar_y),
                size: Size::new(bar_w, bar_h),
                radius: bar_radius,
            },
            triangle: [
                Point::new(left_edge, cy - tri_half_h),
                Point::new(tip_x, cy),
                Point::new(left_edge, cy + tri_half_h),
            ],
            corner_trim,
        }
    } else {
        let bar_x = left_edge;
        let tip_x = bar_x + bar_w - 0.02 * s;
        SkipGlyphGeometry {
            bar: RoundedBar {
                origin: Point::new(bar_x, bar_y),
                size: Size::new(bar_w, bar_h),
                radius: bar_radius,
            },
            triangle: [
                Point::new(right_edge, cy - tri_half_h),
                Point::new(tip_x, cy),
                Point::new(right_edge, cy + tri_half_h),
            ],
            corner_trim,
        }
    }
}

impl<M> canvas::Program<M> for SolidTransportGlyph {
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
        if bounds.width <= 0.5 || bounds.height <= 0.5 {
            return vec![frame.into_geometry()];
        }

        match self.kind {
            SolidTransportGlyphKind::Play => {
                let (vertices, trim) = play_triangle_vertices(bounds.size());
                let path = rounded_triangle_path(vertices, trim);
                frame.fill(&path, self.color);
            }
            SolidTransportGlyphKind::Pause => {
                for bar in pause_bar_rects(bounds.size()) {
                    let path = canvas::Path::rounded_rectangle(
                        bar.origin,
                        bar.size,
                        border::Radius::from(bar.radius),
                    );
                    frame.fill(&path, self.color);
                }
            }
            SolidTransportGlyphKind::SkipPrev => {
                let geom = skip_glyph_geometry(bounds.size(), false);
                let bar = canvas::Path::rounded_rectangle(
                    geom.bar.origin,
                    geom.bar.size,
                    border::Radius::from(geom.bar.radius),
                );
                frame.fill(&bar, self.color);
                let tri = rounded_triangle_path(geom.triangle, geom.corner_trim);
                frame.fill(&tri, self.color);
            }
            SolidTransportGlyphKind::SkipNext => {
                let geom = skip_glyph_geometry(bounds.size(), true);
                let tri = rounded_triangle_path(geom.triangle, geom.corner_trim);
                frame.fill(&tri, self.color);
                let bar = canvas::Path::rounded_rectangle(
                    geom.bar.origin,
                    geom.bar.size,
                    border::Radius::from(geom.bar.radius),
                );
                frame.fill(&bar, self.color);
            }
        }

        vec![frame.into_geometry()]
    }
}

// ---------------------------------------------------------------------------
// 6. play_disc_button & dock_play_button
// ---------------------------------------------------------------------------

/// Signature circular accent play/pause button matching `tokens.css`
/// `.play-disc` (`58px` fallback, `palette.accent` fill, `palette.on_accent`
/// glyph, soft `0 10px 26px rgba(0,0,0,0.35)` elevation shadow) using
/// [`solid_play_glyph`] when paused and [`solid_pause_glyph`] when playing.
pub fn play_disc_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let diameter = if diameter.is_finite() && diameter > 0.0 {
        diameter
    } else {
        58.0
    };
    let icon_size = (diameter * 0.44).round().clamp(12.0, 32.0);
    let icon_color = if on_press.is_some() {
        palette.on_accent
    } else {
        palette.on_accent.scale_alpha(0.55)
    };

    let glyph: Element<'a, M> = if playing {
        solid_pause_glyph(icon_size, icon_color)
    } else {
        solid_play_glyph(icon_size, icon_color)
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
        offset: Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    };
    let hover_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.42),
        offset: Vector::new(0.0, 12.0),
        blur_radius: 30.0,
    };
    let press_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
        offset: Vector::new(0.0, 5.0),
        blur_radius: 14.0,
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

/// Crisp high-contrast circular play/pause button matching `PlayerDock.vue`
/// `.play`: borderless `38px` `palette.ink` disc (off-white in Dark mode,
/// near-black in Light mode) with a `palette.well` icon and optical play
/// alignment — designed for transport docks, stage controls, and miniplayer.
pub fn dock_play_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let diameter = if diameter.is_finite() && diameter > 0.0 {
        diameter
    } else {
        38.0
    };
    let icon_size = (diameter * 0.47).round().clamp(12.0, 32.0);
    let icon_color = if on_press.is_some() {
        palette.well
    } else {
        palette.ink3
    };

    let glyph: Element<'a, M> = if playing {
        solid_pause_glyph(icon_size, icon_color)
    } else {
        solid_play_glyph(icon_size, icon_color)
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
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: palette.ink3,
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
// 7. keybind_chip & format_keybind
// ---------------------------------------------------------------------------

/// Clean Settings shortcut row matching `KeybindInput.vue`: action label on the
/// left, borderless `10px`-radius `palette.ink @ 0.09` shortcut field on the
/// right with split `<kbd>` keycap pills (or `"Press shortcut…"` with an accent
/// tint + `2px` accent outline while `recording`), plus an aligned `36px` clear
/// icon button disabled whenever no binding is set.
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

    let badge_content: Element<'a, M> = if recording {
        text("Press shortcut…")
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(palette.accent)
            .wrapping(text::Wrapping::None)
            .into()
    } else if let Some(keys) = trimmed_binding {
        let mut keycaps = Row::new().spacing(5.0).align_y(Alignment::Center);
        for token in split_keybind_tokens(keys) {
            let cap = container(
                text(token)
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink)
                    .wrapping(text::Wrapping::None),
            )
            .padding(Padding::from([2.0, 8.0]))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            });
            keycaps = keycaps.push(cap);
        }
        keycaps.into()
    } else {
        text("Not set")
            .size(13.5)
            .font(FONT_REGULAR)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None)
            .into()
    };

    let badge = button(
        container(badge_content)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(alignment::Vertical::Center)
            .clip(true),
    )
    .width(Length::Fixed(KEYBIND_FIELD_WIDTH))
    .height(Length::Fixed(KEYBIND_FIELD_HEIGHT))
    .padding(Padding::from([0.0, 14.0]))
    .on_press(on_start_record)
    .style(keybind_badge_style(palette, recording));

    let clear_icon_color = if has_binding {
        palette.ink2
    } else {
        palette.ink2.scale_alpha(0.32)
    };
    let clear_btn = icon_button(
        icons::close(16.0, clear_icon_color).into(),
        36.0,
        false,
        palette,
        has_binding.then_some(on_clear),
    );

    let right_controls = Row::new()
        .spacing(4.0)
        .align_y(Alignment::Center)
        .push(badge)
        .push(clear_btn);

    Row::new()
        .spacing(12.0)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .push(text(label).size(14.5).font(FONT_MEDIUM).color(palette.ink))
        .push(space::horizontal())
        .push(right_controls)
        .into()
}

fn split_keybind_tokens(binding: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let bytes = binding.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' && i > start {
            let seg = binding[start..i].trim();
            if !seg.is_empty() {
                tokens.push(seg);
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < binding.len() {
        let seg = binding[start..].trim();
        if !seg.is_empty() {
            tokens.push(seg);
        }
    }
    tokens
}

fn keybind_badge_style(
    palette: Palette,
    recording: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = KEYBIND_FIELD_RADIUS.into();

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
                    width: 2.0,
                    radius,
                },
                shadow: Shadow::default(),
                ..button::Style::default()
            };
        }

        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius,
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: palette.ink,
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: palette.ink,
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.20))),
                text_color: palette.ink,
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.05))),
                text_color: palette.ink3.scale_alpha(0.50),
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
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

            // Slider style: 4px->6px rail, `ink` fill at rest -> `accent` on hover/drag,
            // handle completely hidden at rest & disabled, revealed as 12px white knob on hover/drag.
            let enabled_slider = slider_style(p, false);
            let disabled_slider = slider_style(p, true);
            let active = enabled_slider(&theme, slider::Status::Active);
            let hovered = enabled_slider(&theme, slider::Status::Hovered);
            let dragged = enabled_slider(&theme, slider::Status::Dragged);
            let dis = disabled_slider(&theme, slider::Status::Hovered);
            assert!((active.rail.width - 4.0).abs() < 1e-5);
            assert!((hovered.rail.width - 6.0).abs() < 1e-5);
            assert!((dragged.rail.width - 6.0).abs() < 1e-5);
            assert!((dis.rail.width - 4.0).abs() < 1e-5);
            assert_eq!(active.rail.backgrounds.0, Background::Color(p.ink));
            assert_eq!(
                active.rail.backgrounds.1,
                Background::Color(p.ink.scale_alpha(0.18))
            );
            assert_eq!(hovered.rail.backgrounds.0, Background::Color(p.accent));
            assert_eq!(dragged.rail.backgrounds.0, Background::Color(p.accent));
            assert_eq!(
                active.handle.shape,
                slider::HandleShape::Circle { radius: 0.0 }
            );
            assert_eq!(
                active.handle.background,
                Background::Color(Color::TRANSPARENT)
            );
            assert!(active.handle.border_width.abs() < 1e-5);
            assert_eq!(
                hovered.handle.shape,
                slider::HandleShape::Circle { radius: 6.0 }
            );
            assert_eq!(hovered.handle.background, Background::Color(Color::WHITE));
            if dark {
                assert!(hovered.handle.border_width.abs() < 1e-5);
            }
            assert_eq!(
                dragged.handle.shape,
                slider::HandleShape::Circle { radius: 6.5 }
            );
            assert_eq!(dragged.handle.background, Background::Color(Color::WHITE));
            assert_eq!(
                dis.handle.shape,
                slider::HandleShape::Circle { radius: 0.0 }
            );
            assert_eq!(dis.handle.background, Background::Color(Color::TRANSPARENT));

            // SeekBar A–B loop colors: `palette.accent @ 0.32` band + crisp accent ticks.
            let (loop_band, loop_tick) = loop_colors(p, false);
            assert_eq!(loop_band, p.accent.scale_alpha(0.32));
            assert_eq!(loop_tick, p.accent);

            // Toggle switch colors: borderless `44×26` pill matching `Toggle.vue`.
            let on = toggle_switch_colors(p, true, false, false);
            let on_hover = toggle_switch_colors(p, true, true, false);
            let off = toggle_switch_colors(p, false, false, false);
            let off_hover = toggle_switch_colors(p, false, true, false);
            let on_dis = toggle_switch_colors(p, true, false, true);
            let off_dis = toggle_switch_colors(p, false, false, true);
            assert_eq!(on.track, p.accent);
            assert_eq!(on.knob, p.on_accent);
            assert_eq!(on_hover.track, mix_color(p.accent, p.ink, 0.12));
            assert_eq!(on_hover.knob, p.on_accent);
            assert_eq!(off.track, p.ink.scale_alpha(0.24));
            assert_eq!(off.knob, p.ink);
            assert_eq!(off_hover.track, p.ink.scale_alpha(0.32));
            assert_eq!(off_hover.knob, p.ink);
            assert_eq!(on_dis.track, p.accent.scale_alpha(0.40));
            assert_eq!(on_dis.knob, p.on_accent.scale_alpha(0.40));
            assert_eq!(on_dis.shadow, Shadow::default());
            assert_eq!(off_dis.track, p.ink.scale_alpha(0.24 * 0.40));
            assert_eq!(off_dis.knob, p.ink.scale_alpha(0.40));
            assert_eq!(off_dis.shadow, Shadow::default());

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

            // Play disc style: bold accent disc, zero border, `0 10px 26px rgba(0,0,0,0.35)` shadow.
            let disc = play_disc_style(p);
            let disc_rest = disc(&theme, button::Status::Active);
            let disc_hover = disc(&theme, button::Status::Hovered);
            assert_eq!(disc_rest.background, Some(Background::Color(p.accent)));
            assert_eq!(disc_rest.text_color, p.on_accent);
            assert!(disc_rest.border.width.abs() < 1e-5);
            assert!(disc_rest.shadow.offset.x.abs() < 1e-5);
            assert!((disc_rest.shadow.offset.y - 10.0).abs() < 1e-5);
            assert!((disc_rest.shadow.blur_radius - 26.0).abs() < 1e-5);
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
                Some(Background::Color(p.ink.scale_alpha(0.15)))
            );
            assert_eq!(dock_dis.text_color, p.ink3);
            assert!(dock_dis.border.width.abs() < 1e-5);

            // Keybind chip style: borderless `ink @ 0.09` (`10px` radius) at rest,
            // `ink @ 0.15` on hover, and accent tint + 2px accent outline when recording.
            let kb_idle = keybind_badge_style(p, false)(&theme, button::Status::Active);
            let kb_hover = keybind_badge_style(p, false)(&theme, button::Status::Hovered);
            let kb_rec = keybind_badge_style(p, true)(&theme, button::Status::Active);
            assert_eq!(
                kb_idle.background,
                Some(Background::Color(p.ink.scale_alpha(0.09)))
            );
            assert!(kb_idle.border.width.abs() < 1e-5);
            assert_eq!(kb_idle.border.radius, border::Radius::from(10.0));
            assert_eq!(
                kb_hover.background,
                Some(Background::Color(p.ink.scale_alpha(0.15)))
            );
            assert!(kb_hover.border.width.abs() < 1e-5);
            assert_eq!(kb_rec.border.color, p.accent);
            assert!((kb_rec.border.width - 2.0).abs() < 1e-5);
            assert_eq!(kb_rec.border.radius, border::Radius::from(10.0));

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
            let _g_play: Element<'_, NonCloneMsg> = solid_play_glyph(18.0, p.well);
            let _g_pause: Element<'_, NonCloneMsg> = solid_pause_glyph(18.0, p.well);
            let _g_prev: Element<'_, NonCloneMsg> = solid_skip_prev_glyph(20.0, p.ink);
            let _g_next: Element<'_, NonCloneMsg> = solid_skip_next_glyph(20.0, p.ink);
            let _g_nan: Element<'_, Msg> = solid_play_glyph(f32::NAN, p.ink);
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

    #[test]
    fn split_keybind_tokens_and_slider_math_handle_edges() {
        assert_eq!(split_keybind_tokens("Ctrl+Alt+P"), vec!["Ctrl", "Alt", "P"]);
        assert_eq!(
            split_keybind_tokens("MediaPlayPause"),
            vec!["MediaPlayPause"]
        );
        assert_eq!(split_keybind_tokens("Ctrl++"), vec!["Ctrl", "+"]);
        assert_eq!(split_keybind_tokens("+"), vec!["+"]);

        let bounds = Rectangle {
            x: 10.0,
            y: 0.0,
            width: 100.0,
            height: 20.0,
        };
        assert!((slider_locate(10.0, bounds, 0.5, 2.0, 0.05) - 0.5).abs() < 1e-5);
        assert!((slider_locate(60.0, bounds, 0.5, 2.0, 0.05) - 1.25).abs() < 1e-5);
        assert!((slider_locate(110.0, bounds, 0.5, 2.0, 0.05) - 2.0).abs() < 1e-5);
        assert!((slider_stepped(1.0, 1.0, 0.5, 2.0, 0.05) - 1.05).abs() < 1e-5);
        assert!((slider_stepped(0.5, -1.0, 0.5, 2.0, 0.05) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn solid_transport_glyph_geometry_is_centered_symmetric_and_in_bounds() {
        let size = Size::new(20.0, 20.0);

        // Play triangle is optically shifted right by +0.07 * size and fits strictly inside bounds.
        let (play_verts, play_trim) = play_triangle_vertices(size);
        let bbox_cx = (play_verts[0].x + play_verts[1].x) * 0.5;
        assert!((bbox_cx - (10.0 + 0.07 * 20.0)).abs() < 1e-4);
        assert!(play_trim > 0.0);
        for pt in play_verts {
            assert!(pt.x > 0.0 && pt.x < size.width);
            assert!(pt.y > 0.0 && pt.y < size.height);
        }

        // Pause bars match 0.24 * size width, 0.66 * size height, 0.18 * size gap, centered.
        let [left_bar, right_bar] = pause_bar_rects(size);
        assert!((left_bar.size.width - 0.24 * 20.0).abs() < 1e-4);
        assert!((left_bar.size.height - 0.66 * 20.0).abs() < 1e-4);
        assert_eq!(left_bar.size, right_bar.size);
        assert_eq!(left_bar.radius, right_bar.radius);
        assert!(
            ((right_bar.origin.x - (left_bar.origin.x + left_bar.size.width)) - 0.18 * 20.0).abs()
                < 1e-4
        );
        assert!(
            ((left_bar.origin.x + right_bar.origin.x + right_bar.size.width) * 0.5 - 10.0).abs()
                < 1e-4
        );

        // Skip prev & skip next are exact horizontal mirrors with 0.13 * size solid bars.
        let prev = skip_glyph_geometry(size, false);
        let next = skip_glyph_geometry(size, true);
        assert!((prev.bar.size.width - 0.13 * 20.0).abs() < 1e-4);
        assert_eq!(prev.bar.size, next.bar.size);
        assert!(
            ((prev.bar.origin.x + next.bar.origin.x + next.bar.size.width) - 20.0).abs() < 1e-4
        );
        for (p, n) in prev.triangle.iter().zip(next.triangle.iter()) {
            assert!(((p.x + n.x) - 20.0).abs() < 1e-4);
            assert!((p.y - n.y).abs() < 1e-4);
            assert!(p.x > 0.0 && p.x < size.width);
            assert!(p.y > 0.0 && p.y < size.height);
        }

        // Degenerate sizes sanitize safely.
        assert_eq!(sanitize_glyph_size(0.0), 18.0);
        assert_eq!(sanitize_glyph_size(-5.0), 18.0);
        assert_eq!(sanitize_glyph_size(f32::NAN), 18.0);
        assert_eq!(sanitize_glyph_size(24.0), 24.0);
    }
}

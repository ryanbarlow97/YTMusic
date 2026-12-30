//! Floating Sound & DSP Popover (`SoundPanel`) for `ytmusic-ui`.
//!
//! Renders an elevated frosted-glass audio control surface anchored bottom-right
//! above `PlayerDock` with a transparent full-window dismiss backdrop and
//! `opaque` click capture:
//!
//! 1. **10-Band Equaliser** — toggle, interactive parametric [`eq_curve`]
//!    spline (`170px`), wrapping preset chips with active highlight and custom
//!    preset deletion, plus inline preset saving.
//! 2. **Dynamics & Volume Curve** — Even loudness & Fine low-volume control.
//! 3. **Speed & Pitch Lock** — full-width `0.5x..=2.0x` slider with clean
//!    speed readout, conditional Reset button, and an always-in-layout `"Keep
//!    pitch"` toggle (dimmed & disabled at `1x`) so dragging never shifts layout.
//! 4. **A–B Loop** — compact Set A / Set B timestamp pills and conditional Clear.
//! 5. **Sleep Timer** — live remaining status badge + Cancel and wrapping
//!    duration / end-of-track preset chips.

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{
    Palette, accent_button_style, ghost_button_style, glass_card_style, pill_button_style,
    subtle_scrollable_style,
};
use crate::widgets::canvas::{EqCurveProps, eq_curve};
use crate::widgets::controls::{icon_button, styled_slider, toggle_switch};
use iced::alignment;
use iced::font;
use iced::mouse;
use iced::widget::{
    button, column, container, mouse_area, opaque, row, rule, scrollable, space, stack, text,
    text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Shadow, Theme, Vector,
};
use ytmusic_core::{EqPreset, clock};

/// Nominal width of the floating Sound & DSP popover in logical pixels.
pub const SOUND_PANEL_WIDTH: f32 = 440.0;

/// Stable widget ID for focusing the custom EQ preset name input.
pub const SOUND_PRESET_NAME_INPUT_ID: &str = "ytmusic-sound-preset-name-input";

const EQ_CURVE_HEIGHT: f32 = 170.0;
const PANEL_MIN_MAX_HEIGHT: f32 = 320.0;
const VIEWPORT_VERTICAL_RESERVE: f32 = 150.0;
const TOP_CLEARANCE: f32 = 62.0; // Clears the 56px TopBar with 6px breathing room.
const BOTTOM_CLEARANCE: f32 = 88.0; // Anchors cleanly above PlayerDock (62 + 88 = 150).
const RIGHT_MARGIN: f32 = 16.0;
const LEFT_MARGIN: f32 = 12.0;
const EQ_PRESET_MATCH_EPSILON: f32 = 0.051;
const SPEED_RESET_EPSILON: f32 = 0.01;
const KEEP_PITCH_DISABLE_EPSILON: f32 = 0.005;
const SLEEP_MINUTE_PRESETS: [u32; 4] = [15, 30, 45, 60];

const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};
const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};
const FONT_BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};
const FONT_MONO_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};
const FONT_MONO_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

/// Computes the maximum allowed height of the floating Sound Panel for a given
/// window viewport height so it never overlaps the 56px TopBar on short windows.
#[must_use]
pub fn sound_panel_max_height(viewport_h: f32) -> f32 {
    if viewport_h.is_finite() {
        (viewport_h - VIEWPORT_VERTICAL_RESERVE).max(PANEL_MIN_MAX_HEIGHT)
    } else {
        PANEL_MIN_MAX_HEIGHT
    }
}

/// Formats a playback speed multiplier cleanly without trailing `.00` zeroes
/// (e.g. `1.0` -> `"1x"`, `1.5` -> `"1.5x"`, `1.25` -> `"1.25x"`, `0.75` -> `"0.75x"`).
#[must_use]
pub fn format_speed_label(speed: f32) -> String {
    let safe = sanitize_speed(speed);
    let hundredths = (safe * 100.0).round() as i32;
    if hundredths % 100 == 0 {
        format!("{}x", hundredths / 100)
    } else if hundredths % 10 == 0 {
        format!("{}.{}x", hundredths / 100, (hundredths % 100) / 10)
    } else {
        format!("{}.{:02}x", hundredths / 100, hundredths % 100)
    }
}

/// Renders the floating Sound & DSP popover overlay anchored bottom-right above
/// `PlayerDock`. Returns `None` when `state.sound.open` is `false`.
pub fn sound_panel_overlay<'a>(state: &'a UiState) -> Option<Element<'a, UiMessage>> {
    if !state.sound.open {
        return None;
    }

    let p = state.palette;
    let max_h = sound_panel_max_height(state.viewport_h);
    let panel_width = if state.viewport_w.is_finite() && state.viewport_w > 120.0 {
        SOUND_PANEL_WIDTH.min((state.viewport_w - RIGHT_MARGIN - LEFT_MARGIN).max(280.0))
    } else {
        SOUND_PANEL_WIDTH
    };

    let header = panel_header(p);

    let sections = column![
        equaliser_section(state, p),
        divider(p),
        dynamics_section(state, p),
        divider(p),
        speed_section(state, p),
        divider(p),
        ab_loop_section(state, p),
        divider(p),
        sleep_timer_section(state, p),
    ]
    .spacing(10.0)
    .padding(Padding {
        top: 12.0,
        right: 16.0,
        bottom: 14.0,
        left: 16.0,
    })
    .width(Length::Fill);

    let body = scrollable(sections)
        .width(Length::Fill)
        .height(Length::Shrink)
        .direction(thin_scrollbar())
        .style(subtle_scrollable_style(p));

    let card = container(
        column![header, divider(p), body]
            .spacing(0.0)
            .width(Length::Fill),
    )
    .width(Length::Fixed(panel_width))
    .max_height(max_h)
    .style(move |_| panel_card_style(p));

    let anchored = container(opaque(card))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Bottom)
        .padding(Padding {
            top: TOP_CLEARANCE,
            right: RIGHT_MARGIN,
            bottom: BOTTOM_CLEARANCE,
            left: LEFT_MARGIN,
        });

    Some(
        stack![transparent_backdrop(UiMessage::ToggleSoundPanel), anchored]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------

fn panel_header<'a>(p: Palette) -> Element<'a, UiMessage> {
    let title = row![
        icons::sliders(16.0, p.accent),
        text("Sound")
            .size(16.0)
            .font(FONT_BOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let close_btn = icon_button(
        icons::close(15.0, p.ink2).into(),
        28.0,
        false,
        p,
        Some(UiMessage::ToggleSoundPanel),
    );

    container(
        row![title, space::horizontal(), close_btn]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .padding(Padding::from([11.0, 16.0]))
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Section 1 — 10-Band Equaliser
// ---------------------------------------------------------------------------

fn equaliser_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let eq_enabled = state.config.sound.equaliser;

    let heading = row![
        text("Equaliser")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        toggle_switch(eq_enabled, false, p, UiMessage::ToggleEqualiser),
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let curve_box = container(eq_curve(
        EqCurveProps {
            gains: state.config.sound.gains,
            enabled: state.config.sound.equaliser,
            palette: p,
        },
        UiMessage::SetEqBand,
        || UiMessage::CommitEq,
    ))
    .width(Length::Fill)
    .height(Length::Fixed(EQ_CURVE_HEIGHT))
    .style(move |_| eq_surface_style(p));

    let mut content = column![heading, curve_box].spacing(8.0).width(Length::Fill);

    if !state.sound.presets.is_empty() {
        let active_preset_id = matching_preset_id(&state.sound.presets, &state.config.sound.gains);

        let chips: Vec<Element<'a, UiMessage>> = state
            .sound
            .presets
            .iter()
            .map(|preset| {
                let is_active = active_preset_id == Some(preset.id.as_str());
                eq_preset_chip(preset, is_active, eq_enabled, p)
            })
            .collect();

        let preset_wrap = row(chips)
            .spacing(6.0)
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(6.0);

        content = content.push(preset_wrap);
    }

    let save_row: Element<'a, UiMessage> = if state.sound.saving_preset {
        let can_save = !state.sound.new_preset_name.trim().is_empty();

        let input = text_input("Preset name…", &state.sound.new_preset_name)
            .id(SOUND_PRESET_NAME_INPUT_ID)
            .size(12.5)
            .padding([6.0, 10.0])
            .width(Length::Fill)
            .style(preset_name_input_style(p))
            .on_input(UiMessage::NewEqPresetNameChanged)
            .on_submit_maybe(can_save.then_some(UiMessage::ConfirmSaveEqPreset));

        let save_btn = button(
            text("Save")
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .padding([6.0, 12.0])
        .style(accent_button_style(p))
        .on_press_maybe(can_save.then_some(UiMessage::ConfirmSaveEqPreset));

        let cancel_btn = button(
            text("Cancel")
                .size(12.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([6.0, 10.0])
        .style(ghost_button_style(p))
        .on_press(UiMessage::CancelSaveEqPreset);

        row![input, save_btn, cancel_btn]
            .spacing(6.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    } else {
        button(
            text("+ Save preset")
                .size(12.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([5.0, 10.0])
        .style(ghost_pill_button_style(p))
        .on_press(UiMessage::StartSaveEqPreset)
        .into()
    };

    content.push(save_row).into()
}

fn eq_preset_chip<'a>(
    preset: &'a EqPreset,
    is_active: bool,
    eq_enabled: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let label_font = if is_active {
        FONT_SEMIBOLD
    } else {
        FONT_MEDIUM
    };

    if !preset.custom {
        return button(
            text(preset.name.as_str())
                .size(12.0)
                .font(label_font)
                .wrapping(text::Wrapping::None),
        )
        .padding([5.0, 11.0])
        .style(preset_pill_button_style(p, is_active, eq_enabled))
        .on_press(UiMessage::ApplyEqPreset(preset.id.clone()))
        .into();
    }

    let apply_btn = button(
        text(preset.name.as_str())
            .size(12.0)
            .font(label_font)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding {
        top: 5.0,
        right: 4.0,
        bottom: 5.0,
        left: 11.0,
    })
    .style(custom_preset_label_style(p, is_active, eq_enabled))
    .on_press(UiMessage::ApplyEqPreset(preset.id.clone()));

    let delete_icon_color = if is_active && eq_enabled {
        p.on_accent.scale_alpha(0.84)
    } else {
        p.ink3
    };

    let delete_btn = button(container(icons::close(10.5, delete_icon_color)).center(Length::Fill))
        .width(Length::Fixed(18.0))
        .height(Length::Fixed(18.0))
        .padding(0.0)
        .style(custom_preset_delete_style(p, is_active, eq_enabled))
        .on_press(UiMessage::DeleteCustomEqPreset(preset.id.clone()));

    container(
        row![apply_btn, delete_btn]
            .spacing(2.0)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 4.0,
        bottom: 0.0,
        left: 0.0,
    })
    .style(move |_| custom_preset_shell_style(p, is_active, eq_enabled))
    .into()
}

// ---------------------------------------------------------------------------
// Section 2 — Dynamics & Volume Curve
// ---------------------------------------------------------------------------

fn dynamics_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    column![
        toggle_setting_row(
            "Even loudness",
            "Gently balances quiet and loud tracks",
            state.config.sound.even_loudness,
            false,
            p,
            UiMessage::ToggleEvenLoudness,
        ),
        toggle_setting_row(
            "Fine low-volume control",
            "Smooth cubic curve for quiet listening",
            state.config.sound.ratio_volume,
            false,
            p,
            UiMessage::ToggleRatioVolume,
        ),
    ]
    .spacing(8.0)
    .width(Length::Fill)
    .into()
}

fn toggle_setting_row<'a>(
    title: &'a str,
    caption: &'a str,
    value: bool,
    disabled: bool,
    p: Palette,
    on_toggle: impl Fn(bool) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    let title_color = if disabled { p.ink3 } else { p.ink };
    let caption_color = if disabled {
        p.ink3.scale_alpha(0.65)
    } else {
        p.ink3
    };

    let labels = column![
        text(title)
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(title_color)
            .wrapping(text::Wrapping::WordOrGlyph),
        text(caption)
            .size(11.5)
            .color(caption_color)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(2.0)
    .width(Length::Fill);

    row![labels, toggle_switch(value, disabled, p, on_toggle)]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Section 3 — Speed & Pitch Lock (Zero Slider Width / Layout Jump)
// ---------------------------------------------------------------------------

fn speed_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let speed = sanitize_speed(state.config.sound.speed);
    let show_reset = is_speed_reset_visible(speed);
    let pitch_disabled = is_keep_pitch_disabled(speed);

    // Header row sits ABOVE the full-width slider at fixed height so showing/hiding
    // Reset or changing "1x" -> "1.25x" NEVER shifts slider width or position.
    let mut header = row![
        text("Playback speed")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
    ]
    .spacing(8.0)
    .height(Length::Fixed(24.0))
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if show_reset {
        let reset_btn = button(
            row![
                icons::refresh(11.0, p.ink2),
                text("Reset")
                    .size(11.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(4.0)
            .align_y(Alignment::Center),
        )
        .padding([3.0, 8.0])
        .style(ghost_pill_button_style(p))
        .on_press(UiMessage::ResetSpeed);

        header = header.push(reset_btn);
    }

    let speed_pill = container(
        text(format_speed_label(speed))
            .size(12.0)
            .font(FONT_MONO_SEMIBOLD)
            .color(if show_reset { p.accent } else { p.ink2 })
            .wrapping(text::Wrapping::None),
    )
    .padding([3.0, 8.0])
    .style(move |_| speed_badge_style(p, show_reset));

    header = header.push(speed_pill);

    let speed_slider = styled_slider(
        0.5..=2.0,
        state.config.sound.speed,
        0.05,
        false,
        p,
        UiMessage::SetSpeed,
        Some(UiMessage::CommitSpeed),
    );

    let scale_ticks = container(
        row![
            text("0.5x").size(10.5).color(p.ink3),
            space::horizontal(),
            text("1x").size(10.5).color(p.ink3),
            space::horizontal(),
            text("1.5x").size(10.5).color(p.ink3),
            space::horizontal(),
            text("2x").size(10.5).color(p.ink3),
        ]
        .width(Length::Fill),
    )
    .padding(Padding::from([0.0, 4.0]))
    .width(Length::Fill);

    let slider_block = column![speed_slider, scale_ticks]
        .spacing(2.0)
        .width(Length::Fill);

    // ALWAYS rendered in layout: dimmed & disabled near 1.0x to guarantee zero layout shift.
    let pitch_row = row![
        text("Keep pitch")
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(if pitch_disabled { p.ink3 } else { p.ink })
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        toggle_switch(
            state.config.sound.keep_pitch,
            pitch_disabled,
            p,
            UiMessage::ToggleKeepPitch,
        ),
    ]
    .spacing(12.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    column![header, slider_block, pitch_row]
        .spacing(7.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Section 4 — A–B Loop
// ---------------------------------------------------------------------------

fn ab_loop_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let loop_a = state.sound.loop_a.filter(|v| v.is_finite());
    let loop_b = state.sound.loop_b.filter(|v| v.is_finite());
    let has_loop = loop_a.is_some() || loop_b.is_some();

    let label_a = match loop_a {
        Some(secs) => format!("A {}", clock(secs)),
        None => "Set A".to_string(),
    };
    let label_b = match loop_b {
        Some(secs) => format!("B {}", clock(secs)),
        None => "Set B".to_string(),
    };

    let btn_a = button(
        text(label_a)
            .size(12.0)
            .font(if loop_a.is_some() {
                FONT_MONO_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .wrapping(text::Wrapping::None),
    )
    .padding([5.0, 10.0])
    .style(pill_button_style(p, loop_a.is_some()))
    .on_press(UiMessage::LoopSetA);

    let btn_b = button(
        text(label_b)
            .size(12.0)
            .font(if loop_b.is_some() {
                FONT_MONO_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .wrapping(text::Wrapping::None),
    )
    .padding([5.0, 10.0])
    .style(pill_button_style(p, loop_b.is_some()))
    .on_press(UiMessage::LoopSetB);

    let mut controls = row![btn_a, btn_b].spacing(6.0).align_y(Alignment::Center);

    if has_loop {
        let clear_btn = button(
            text("Clear")
                .size(12.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([5.0, 9.0])
        .style(ghost_pill_button_style(p))
        .on_press(UiMessage::LoopClear);

        controls = controls.push(clear_btn);
    }

    row![
        row![
            icons::repeat(14.0, if has_loop { p.accent } else { p.ink2 }),
            text("Loop section")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(p.ink)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
        space::horizontal(),
        controls,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Section 5 — Sleep Timer
// ---------------------------------------------------------------------------

fn sleep_timer_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let sleep_status = state
        .sound
        .sleep_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(state.sound.sleep_end_of_track.then_some("End of track"));
    let is_active = sleep_status.is_some();

    let mut header = row![
        row![
            icons::moon(14.0, if is_active { p.accent } else { p.ink2 }),
            text("Sleep timer")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(p.ink)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
        space::horizontal(),
    ]
    .spacing(6.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if let Some(label) = sleep_status {
        let status_pill = container(
            row![
                icons::clock(11.5, p.accent),
                text(label)
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(p.accent)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding([3.0, 9.0])
        .style(move |_| sleep_status_pill_style(p));

        let cancel_btn = button(
            text("Cancel")
                .size(11.5)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([4.0, 9.0])
        .style(ghost_pill_button_style(p))
        .on_press(UiMessage::SleepCancel);

        header = header.push(status_pill).push(cancel_btn);
    }

    let mut chips: Vec<Element<'a, UiMessage>> = Vec::with_capacity(SLEEP_MINUTE_PRESETS.len() + 1);

    for mins in SLEEP_MINUTE_PRESETS {
        let chip = button(
            text(format!("{mins}m"))
                .size(12.0)
                .font(FONT_MONO_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([5.0, 11.0])
        .style(pill_button_style(p, false))
        .on_press(UiMessage::SleepSetMinutes(mins));

        chips.push(chip.into());
    }

    let end_of_track_active =
        state.sound.sleep_end_of_track || sleep_status == Some("End of track");
    let end_of_track_chip = button(
        text("End of track")
            .size(12.0)
            .font(if end_of_track_active {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .wrapping(text::Wrapping::None),
    )
    .padding([5.0, 11.0])
    .style(pill_button_style(p, end_of_track_active))
    .on_press(UiMessage::SleepSetEndOfTrack);

    chips.push(end_of_track_chip.into());

    let chip_wrap = row(chips)
        .spacing(6.0)
        .width(Length::Fill)
        .wrap()
        .vertical_spacing(6.0);

    column![header, chip_wrap]
        .spacing(8.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Pure Helpers
// ---------------------------------------------------------------------------

#[inline]
fn sanitize_speed(speed: f32) -> f32 {
    if speed.is_finite() {
        speed.clamp(0.5, 2.0)
    } else {
        1.0
    }
}

#[inline]
fn is_speed_reset_visible(speed: f32) -> bool {
    (sanitize_speed(speed) - 1.0).abs() > SPEED_RESET_EPSILON
}

#[inline]
fn is_keep_pitch_disabled(speed: f32) -> bool {
    (sanitize_speed(speed) - 1.0).abs() <= KEEP_PITCH_DISABLE_EPSILON
}

fn preset_matches_gains(preset: &EqPreset, gains: &[f32; 10]) -> bool {
    preset
        .gains
        .iter()
        .zip(gains.iter())
        .all(|(&a, &b)| a.is_finite() && b.is_finite() && (a - b).abs() <= EQ_PRESET_MATCH_EPSILON)
}

fn matching_preset_id<'a>(presets: &'a [EqPreset], gains: &[f32; 10]) -> Option<&'a str> {
    presets
        .iter()
        .find(|preset| preset_matches_gains(preset, gains))
        .map(|preset| preset.id.as_str())
}

// ---------------------------------------------------------------------------
// Shared Chrome & Styling Helpers
// ---------------------------------------------------------------------------

fn transparent_backdrop<'a>(on_close: UiMessage) -> Element<'a, UiMessage> {
    let layer = container(space()).width(Length::Fill).height(Length::Fill);

    mouse_area(layer)
        .on_press(on_close.clone())
        .on_right_press(on_close)
        .interaction(mouse::Interaction::Idle)
        .into()
}

fn divider<'a>(p: Palette) -> Element<'a, UiMessage> {
    rule::horizontal(1.0)
        .style(move |_| rule::Style {
            color: p.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .scroller_width(6.0)
            .margin(2.0),
    )
}

fn panel_card_style(p: Palette) -> container::Style {
    let base = glass_card_style(p, 16.0);
    let glass_bg = Color {
        a: if p.dark { 0.94 } else { 0.96 },
        ..p.glass
    };
    let shadow = if p.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.54),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 36.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 30.0,
        }
    };

    container::Style {
        background: Some(Background::Color(glass_bg)),
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow,
        ..base
    }
}

fn eq_surface_style(p: Palette) -> container::Style {
    let bg = if p.dark {
        p.well.scale_alpha(0.68)
    } else {
        p.raise.scale_alpha(0.55)
    };
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    }
}

fn speed_badge_style(p: Palette, altered: bool) -> container::Style {
    let (bg, border_color) = if altered {
        (
            p.accent.scale_alpha(if p.dark { 0.18 } else { 0.12 }),
            p.accent.scale_alpha(0.38),
        )
    } else {
        (p.raise, p.border)
    };

    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    }
}

fn sleep_status_pill_style(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
            0.18
        } else {
            0.12
        }))),
        border: Border {
            color: p.accent.scale_alpha(0.36),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    }
}

fn preset_pill_button_style(
    p: Palette,
    is_active: bool,
    eq_enabled: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let active_pill = pill_button_style(p, true);
    let inactive_pill = pill_button_style(p, false);
    let bypassed_bg = p.accent.scale_alpha(if p.dark { 0.16 } else { 0.12 });
    let bypassed_hover = p.accent.scale_alpha(if p.dark { 0.24 } else { 0.18 });
    let bypassed_border = p.accent.scale_alpha(0.42);

    move |theme, status| {
        if is_active && eq_enabled {
            return active_pill(theme, status);
        }
        if is_active {
            let border = Border {
                color: bypassed_border,
                width: 1.0,
                radius: 999.0.into(),
            };
            return match status {
                button::Status::Hovered | button::Status::Pressed => button::Style {
                    background: Some(Background::Color(bypassed_hover)),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(bypassed_bg.scale_alpha(0.50))),
                    text_color: p.ink3,
                    border,
                    ..button::Style::default()
                },
                button::Status::Active => button::Style {
                    background: Some(Background::Color(bypassed_bg)),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
            };
        }
        inactive_pill(theme, status)
    }
}

fn custom_preset_shell_style(p: Palette, is_active: bool, eq_enabled: bool) -> container::Style {
    if is_active && eq_enabled {
        container::Style {
            background: Some(Background::Color(p.accent)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        }
    } else if is_active {
        container::Style {
            background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                0.16
            } else {
                0.12
            }))),
            border: Border {
                color: p.accent.scale_alpha(0.42),
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        }
    } else {
        container::Style {
            background: Some(Background::Color(p.raise)),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        }
    }
}

fn custom_preset_label_style(
    p: Palette,
    is_active: bool,
    eq_enabled: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let fg = if is_active && eq_enabled {
        p.on_accent
    } else {
        p.ink
    };
    let hover_bg = if is_active && eq_enabled {
        p.on_accent.scale_alpha(0.10)
    } else {
        p.ink.scale_alpha(if p.dark { 0.08 } else { 0.06 })
    };
    let press_bg = if is_active && eq_enabled {
        p.on_accent.scale_alpha(0.16)
    } else {
        p.ink.scale_alpha(if p.dark { 0.13 } else { 0.10 })
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: fg.scale_alpha(0.50),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn custom_preset_delete_style(
    p: Palette,
    is_active: bool,
    eq_enabled: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = if is_active && eq_enabled {
        p.on_accent.scale_alpha(0.20)
    } else {
        p.danger.scale_alpha(if p.dark { 0.22 } else { 0.16 })
    };
    let press_bg = if is_active && eq_enabled {
        p.on_accent.scale_alpha(0.32)
    } else {
        p.danger.scale_alpha(if p.dark { 0.32 } else { 0.24 })
    };
    let fg = if is_active && eq_enabled {
        p.on_accent
    } else {
        p.ink3
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: fg.scale_alpha(0.40),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn ghost_pill_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if p.dark { 0.10 } else { 0.07 };
    let press_alpha = if p.dark { 0.16 } else { 0.12 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(hover_alpha))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(press_alpha))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3.scale_alpha(0.50),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn preset_name_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| {
        let base = text_input::Style {
            background: Background::Color(p.surface),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 8.0.into(),
            },
            icon: p.ink3,
            placeholder: p.ink3,
            value: p.ink,
            selection,
        };

        match status {
            text_input::Status::Active => base,
            text_input::Status::Hovered => text_input::Style {
                border: Border {
                    color: p.border_strong,
                    ..base.border
                },
                ..base
            },
            text_input::Status::Focused { .. } => text_input::Style {
                border: Border {
                    color: p.accent,
                    width: 1.5,
                    ..base.border
                },
                ..base
            },
            text_input::Status::Disabled => text_input::Style {
                background: Background::Color(p.raise.scale_alpha(0.55)),
                border: Border {
                    color: p.border.scale_alpha(0.55),
                    ..base.border
                },
                value: p.ink3,
                placeholder: p.ink3.scale_alpha(0.70),
                ..base
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::builtin_eq_presets;

    #[test]
    fn sound_panel_returns_none_when_closed() {
        let state = UiState::default();
        assert!(!state.sound.open);
        assert!(sound_panel_overlay(&state).is_none());
    }

    #[test]
    fn sound_panel_max_height_respects_short_windows_and_top_bar() {
        assert_eq!(sound_panel_max_height(880.0), 730.0);
        assert_eq!(sound_panel_max_height(600.0), 450.0);
        assert_eq!(sound_panel_max_height(470.0), 320.0);
        assert_eq!(sound_panel_max_height(400.0), 320.0);
        assert_eq!(sound_panel_max_height(f32::NAN), 320.0);
        assert_eq!(TOP_CLEARANCE + BOTTOM_CLEARANCE, VIEWPORT_VERTICAL_RESERVE);
        const { assert!(TOP_CLEARANCE > 56.0) };
    }

    #[test]
    fn speed_label_formats_cleanly_without_trailing_zeros() {
        assert_eq!(format_speed_label(0.5), "0.5x");
        assert_eq!(format_speed_label(0.55), "0.55x");
        assert_eq!(format_speed_label(0.75), "0.75x");
        assert_eq!(format_speed_label(1.0), "1x");
        assert_eq!(format_speed_label(1.05), "1.05x");
        assert_eq!(format_speed_label(1.10), "1.1x");
        assert_eq!(format_speed_label(1.150_000_1), "1.15x");
        assert_eq!(format_speed_label(1.25), "1.25x");
        assert_eq!(format_speed_label(1.5), "1.5x");
        assert_eq!(format_speed_label(2.0), "2x");
        assert_eq!(format_speed_label(f32::NAN), "1x");
    }

    #[test]
    fn speed_reset_and_keep_pitch_thresholds_match_spec() {
        assert!(!is_speed_reset_visible(1.0));
        assert!(!is_speed_reset_visible(1.005));
        assert!(is_speed_reset_visible(1.05));
        assert!(is_speed_reset_visible(0.75));

        assert!(is_keep_pitch_disabled(1.0));
        assert!(is_keep_pitch_disabled(1.004));
        assert!(is_keep_pitch_disabled(0.996));
        assert!(!is_keep_pitch_disabled(1.05));
        assert!(!is_keep_pitch_disabled(0.95));
    }

    #[test]
    fn matching_preset_detects_exact_and_near_equal_gains() {
        let presets = builtin_eq_presets();
        assert_eq!(matching_preset_id(&presets, &[0.0; 10]), Some("flat"));

        let bass = presets
            .iter()
            .find(|p| p.id == "bass_boost")
            .expect("bass_boost preset");
        let mut drifted = bass.gains;
        drifted[0] += 0.01;
        assert_eq!(matching_preset_id(&presets, &drifted), Some("bass_boost"));

        let custom = [3.0, -2.0, 1.0, 0.0, 4.0, -1.0, 2.0, 0.5, -3.0, 1.5];
        assert_eq!(matching_preset_id(&presets, &custom), None);
    }

    #[test]
    fn sound_panel_builds_across_all_ui_states_and_themes() {
        let mut presets = builtin_eq_presets();
        presets.push(EqPreset {
            id: "custom_warm".into(),
            name: "Warm Vinyl".into(),
            gains: [2.5, 2.0, 1.0, 0.5, 0.0, -0.5, -1.0, -1.5, -2.0, -2.5],
            custom: true,
        });

        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            state.sound.open = true;
            state.sound.presets = presets.clone();

            // Default state (1x speed -> Keep pitch dimmed & disabled, EQ off, no loop/sleep)
            assert!(sound_panel_overlay(&state).is_some());

            // Active DSP state (EQ on, custom preset active, saving form, speed 1.25x, A-B loop, sleep countdown)
            state.config.sound.equaliser = true;
            state.config.sound.gains = presets.last().expect("custom").gains;
            state.config.sound.even_loudness = true;
            state.config.sound.ratio_volume = true;
            state.config.sound.speed = 1.25;
            state.config.sound.keep_pitch = true;
            state.sound.saving_preset = true;
            state.sound.new_preset_name = "Studio Night".into();
            state.sound.loop_a = Some(24.0);
            state.sound.loop_b = Some(92.0);
            state.sound.sleep_label = Some("15 min".into());
            state.viewport_h = 540.0;
            assert!(sound_panel_overlay(&state).is_some());

            // End-of-track sleep timer + short viewport
            state.sound.saving_preset = false;
            state.sound.sleep_label = Some("End of track".into());
            state.sound.sleep_end_of_track = true;
            state.viewport_h = 440.0;
            assert!(sound_panel_overlay(&state).is_some());
        }
    }
}

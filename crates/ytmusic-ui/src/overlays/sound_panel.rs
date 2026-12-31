//! Floating Sound & DSP Popover (`SoundPanel`) for `ytmusic-ui`.
//!
//! Mirrors the compact layout, typography, and controls of the Sound popover:
//! opaque velvet artwork-tinted `raise` surface (`width: 560.0`, `20px` radius,
//! whisper specular `--rim` + deep `--shadow-float`, zero transparent bleed-through,
//! zero inner section boxes) anchored cleanly above `PlayerDock` (`bottom: 112.0`,
//! `right: 20.0`), with transparent click-away dismissal, `opaque` pointer capture,
//! and an invisible-at-rest scrollbar only if a very short viewport overflows:
//!
//! 1. **10-Band Equaliser** — toggle, borderless wrapping preset chips with
//!    inverted active state, custom preset deletion, and inline `Save preset` /
//!    `Reset` action pills directly above the borderless interactive [`EqCurve`]
//!    canvas.
//! 2. **Even out the volume** — single-line loudness levelling toggle.
//! 3. **Playback speed** — speedometer icon, speed readout (`1×` / `vinyl pitch`),
//!    inline `0.75×`..`2×` chips, and a compact `.speed-extra` row pairing the
//!    `0.5×..=2×` slider with an always-in-layout `"Keep pitch"` toggle (dimmed &
//!    disabled at `1×` for zero layout shift).
//! 4. **Loop section** — live A–B loop span summary with `Mark A` (`A mm:ss`),
//!    `Mark B` (`B mm:ss`), and conditional `Clear` pills (hidden on live streams).
//! 5. **Sound quality** — active codec/bitrate readout with `High` / `Normal` / `Low`
//!    selector pills.
//! 6. **Sleep timer** — moon icon, live countdown status, `15m` / `30m` / `45m` /
//!    `60m` / `End of track` pills, and conditional `Cancel`.

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::Palette;
use crate::widgets::canvas::{EqCurve, EqCurveProps};
use crate::widgets::controls::{icon_button, styled_slider, toggle_switch};
use crate::widgets::smooth_scroll::smooth;
use iced::alignment;
use iced::font;
use iced::mouse;
use iced::widget::{
    button, canvas, column, container, mouse_area, opaque, row, rule, scrollable, space, stack,
    text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Shadow, Theme, Vector,
};
use lucide_icons::iced as lc;
use ytmusic_core::{AudioQuality, EqPreset, clock};

/// Nominal width of the floating Sound & DSP popover in logical pixels.
pub const SOUND_PANEL_WIDTH: f32 = 560.0;

/// Stable widget ID for focusing the custom EQ preset name input.
pub const SOUND_PRESET_NAME_INPUT_ID: &str = "ytmusic-sound-preset-name-input";

const PANEL_RADIUS: f32 = 20.0;
const PANEL_MIN_MAX_HEIGHT: f32 = 320.0;
const TOP_CLEARANCE: f32 = 62.0; // Clears the 56px TopBar with 6px breathing room.
const BOTTOM_CLEARANCE: f32 = 112.0; // Anchors cleanly above the 80px PlayerDock (`80 + 32`).
const VIEWPORT_VERTICAL_RESERVE: f32 = TOP_CLEARANCE + BOTTOM_CLEARANCE;
const RIGHT_MARGIN: f32 = 20.0;
const LEFT_MARGIN: f32 = 20.0;
const SHORT_VIEWPORT_HEIGHT: f32 = 760.0;
const COMPACT_PANEL_WIDTH: f32 = 490.0;
const EQ_CANVAS_HEIGHT_NORMAL: f32 = 150.0;
const EQ_CANVAS_HEIGHT_SHORT: f32 = 126.0;
const PILL_HEIGHT: f32 = 28.0;
const EQ_PRESET_MATCH_EPSILON: f32 = 0.051;
const EQ_DIRTY_EPSILON: f32 = 0.01;
const SPEED_RESET_EPSILON: f32 = 0.01;
const KEEP_PITCH_DISABLE_EPSILON: f32 = 0.005;
const SPEED_PRESETS: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];
const SLEEP_MINUTE_PRESETS: [u32; 4] = [15, 30, 45, 60];

const FONT_MEDIUM: Font = Font {
    family: font::Family::Name("Mona Sans"),
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};
const FONT_SEMIBOLD: Font = Font {
    family: font::Family::Name("Mona Sans"),
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};
const FONT_BOLD: Font = Font {
    family: font::Family::Name("Mona Sans"),
    weight: font::Weight::Bold,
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
/// the floating dock. Returns `None` when `state.sound.open` is `false`.
pub fn sound_panel_overlay<'a>(state: &'a UiState) -> Option<Element<'a, UiMessage>> {
    if !state.sound.open {
        return None;
    }

    let p = state.shell_palette;
    let max_h = sound_panel_max_height(state.viewport_h);
    let is_short = state.viewport_h.is_finite() && state.viewport_h <= SHORT_VIEWPORT_HEIGHT;
    let panel_width = if state.viewport_w.is_finite() && state.viewport_w > 120.0 {
        SOUND_PANEL_WIDTH.min((state.viewport_w - RIGHT_MARGIN - LEFT_MARGIN).max(280.0))
    } else {
        SOUND_PANEL_WIDTH
    };
    let compact_width = panel_width < COMPACT_PANEL_WIDTH;
    let section_gap = if is_short { 8.0 } else { 10.0 };
    let section_top_pad = if is_short { 8.0 } else { 10.0 };
    let horiz_pad = if is_short { 18.0 } else { 20.0 };

    let header = panel_header(p, is_short);

    let mut sections = column![
        equaliser_section(state, p, is_short),
        even_volume_section(state, p),
        speed_section(state, p, compact_width, section_top_pad, is_short),
    ]
    .spacing(section_gap)
    .padding(Padding {
        top: if is_short { 0.0 } else { 2.0 },
        right: horiz_pad,
        bottom: if is_short { 12.0 } else { 16.0 },
        left: horiz_pad,
    })
    .width(Length::Fill);

    let is_live = state.player.track.as_ref().is_some_and(|t| t.is_live);
    if !is_live {
        sections = sections.push(ab_loop_section(state, p, compact_width, section_top_pad));
    }

    sections = sections
        .push(sound_quality_section(state, p, compact_width))
        .push(sleep_timer_section(
            state,
            p,
            compact_width,
            section_top_pad,
        ));

    let body = smooth(
        scrollable(sections)
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(thin_scrollbar())
            .style(invisible_at_rest_scrollable_style(p)),
    );

    let card = container(column![header, body].spacing(0.0).width(Length::Fill))
        .width(Length::Fixed(panel_width))
        .max_height(max_h)
        .clip(true)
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

fn panel_header<'a>(p: Palette, is_short: bool) -> Element<'a, UiMessage> {
    let title = text("Sound")
        .size(21.0)
        .font(FONT_BOLD)
        .color(p.ink)
        .wrapping(text::Wrapping::None);

    let close_btn = icon_button(
        icons::close(16.0, p.ink2).into(),
        32.0,
        false,
        p,
        Some(UiMessage::ToggleSoundPanel),
    );

    let padding = if is_short {
        Padding {
            top: 10.0,
            right: 10.0,
            bottom: 4.0,
            left: 18.0,
        }
    } else {
        Padding {
            top: 12.0,
            right: 12.0,
            bottom: 6.0,
            left: 20.0,
        }
    };

    container(
        row![title, space::horizontal(), close_btn]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .padding(padding)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Section 1 — 10-Band Equaliser (Presets above open EQ Curve, zero boxes)
// ---------------------------------------------------------------------------

fn equaliser_section<'a>(state: &'a UiState, p: Palette, is_short: bool) -> Element<'a, UiMessage> {
    let eq_enabled = state.config.sound.equaliser;
    let dirty_eq = has_non_flat_gains(&state.config.sound.gains);
    let active_preset_id = matching_preset_id(&state.sound.presets, &state.config.sound.gains);

    let heading = row![
        text("Equaliser")
            .size(14.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        toggle_switch(eq_enabled, false, p, UiMessage::ToggleEqualiser),
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut chips: Vec<Element<'a, UiMessage>> = state
        .sound
        .presets
        .iter()
        .map(|preset| {
            let is_active = eq_enabled && active_preset_id == Some(preset.id.as_str());
            eq_preset_chip(preset, is_active, p)
        })
        .collect();

    if state.sound.saving_preset {
        let can_save = !state.sound.new_preset_name.trim().is_empty();

        let input = text_input("Preset name", &state.sound.new_preset_name)
            .id(SOUND_PRESET_NAME_INPUT_ID)
            .size(12.5)
            .padding([6.0, 10.0])
            .width(Length::Fixed(132.0))
            .style(preset_name_input_style(p))
            .on_input(UiMessage::NewEqPresetNameChanged)
            .on_submit_maybe(can_save.then_some(UiMessage::ConfirmSaveEqPreset));

        let save_btn = button(
            container(
                text("Save")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .center_y(Length::Fill),
        )
        .height(Length::Fixed(PILL_HEIGHT))
        .padding([0.0, 12.0])
        .style(chip_pill_style(p, true))
        .on_press_maybe(can_save.then_some(UiMessage::ConfirmSaveEqPreset));

        let cancel_btn = button(container(icons::close(12.0, p.ink2)).center(Length::Fill))
            .width(Length::Fixed(PILL_HEIGHT))
            .height(Length::Fixed(PILL_HEIGHT))
            .padding(0.0)
            .style(action_pill_style(p))
            .on_press(UiMessage::CancelSaveEqPreset);

        chips.push(
            row![input, save_btn, cancel_btn]
                .spacing(5.0)
                .align_y(Alignment::Center)
                .into(),
        );
    } else if eq_enabled && active_preset_id.is_none() && dirty_eq {
        let save_pill = button(
            container(
                row![
                    lc::icon_save().size(13.0),
                    text("Save preset")
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5.0)
                .align_y(Alignment::Center),
            )
            .center_y(Length::Fill),
        )
        .height(Length::Fixed(PILL_HEIGHT))
        .padding([0.0, 11.0])
        .style(action_pill_style(p))
        .on_press(UiMessage::StartSaveEqPreset);

        chips.push(save_pill.into());
    }

    if dirty_eq && let Some(flat_id) = flat_preset_id(&state.sound.presets) {
        let reset_pill = button(
            container(
                row![
                    lc::icon_rotate_ccw().size(13.0),
                    text("Reset")
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5.0)
                .align_y(Alignment::Center),
            )
            .center_y(Length::Fill),
        )
        .height(Length::Fixed(PILL_HEIGHT))
        .padding([0.0, 11.0])
        .style(action_pill_style(p))
        .on_press(UiMessage::ApplyEqPreset(flat_id.to_owned()));

        chips.push(reset_pill.into());
    }

    let eq_height = if is_short {
        EQ_CANVAS_HEIGHT_SHORT
    } else {
        EQ_CANVAS_HEIGHT_NORMAL
    };

    // Borderless 10-band parametric EQ canvas directly on the velvet surface.
    let curve: Element<'a, UiMessage> = canvas(EqCurve::new(
        EqCurveProps {
            gains: if eq_enabled {
                state.config.sound.gains
            } else {
                [0.0; 10]
            },
            enabled: eq_enabled,
            palette: p,
        },
        UiMessage::SetEqBand,
        || UiMessage::CommitEq,
    ))
    .width(Length::Fill)
    .height(Length::Fixed(eq_height))
    .into();

    let mut content = column![heading]
        .spacing(if is_short { 6.0 } else { 8.0 })
        .width(Length::Fill);

    if !chips.is_empty() {
        let preset_wrap = row(chips)
            .spacing(6.0)
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(6.0);
        content = content.push(preset_wrap);
    }

    content.push(curve).into()
}

fn eq_preset_chip<'a>(preset: &'a EqPreset, is_active: bool, p: Palette) -> Element<'a, UiMessage> {
    if !preset.custom {
        return pill_button(
            preset.name.as_str(),
            is_active,
            11.0,
            p,
            UiMessage::ApplyEqPreset(preset.id.clone()),
        );
    }

    let apply_btn = button(
        container(
            text(preset.name.as_str())
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .center_y(Length::Fill),
    )
    .height(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 4.0,
        bottom: 0.0,
        left: 11.0,
    })
    .style(custom_preset_label_style(p, is_active))
    .on_press(UiMessage::ApplyEqPreset(preset.id.clone()));

    let delete_icon_color = if is_active {
        p.well.scale_alpha(0.78)
    } else {
        p.ink2
    };

    let delete_btn = button(container(icons::close(11.0, delete_icon_color)).center(Length::Fill))
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0))
        .padding(0.0)
        .style(custom_preset_delete_style(p, is_active))
        .on_press(UiMessage::DeleteCustomEqPreset(preset.id.clone()));

    container(
        row![apply_btn, delete_btn]
            .spacing(1.0)
            .align_y(Alignment::Center)
            .height(Length::Fill),
    )
    .height(Length::Fixed(PILL_HEIGHT))
    .padding(Padding {
        top: 0.0,
        right: 3.0,
        bottom: 0.0,
        left: 0.0,
    })
    .style(move |_| custom_preset_shell_style(p, is_active))
    .into()
}

// ---------------------------------------------------------------------------
// Section 2 — Even out the volume
// ---------------------------------------------------------------------------

fn even_volume_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let labels = column![
        text("Even out the volume")
            .size(14.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::WordOrGlyph),
        text("Lifts quiet passages and softens loud ones.")
            .size(12.0)
            .color(p.ink2)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(1.0)
    .width(Length::Fill);

    row![
        labels,
        toggle_switch(
            state.config.sound.even_loudness,
            false,
            p,
            UiMessage::ToggleEvenLoudness,
        ),
    ]
    .spacing(14.0)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Section 3 — Playback speed & inline Keep pitch
// ---------------------------------------------------------------------------

fn speed_section<'a>(
    state: &'a UiState,
    p: Palette,
    compact_width: bool,
    top_pad: f32,
    is_short: bool,
) -> Element<'a, UiMessage> {
    let speed = sanitize_speed(state.config.sound.speed);
    let pitch_disabled = is_keep_pitch_disabled(speed);

    let speed_sub = if is_speed_reset_visible(speed) && !state.config.sound.keep_pitch {
        format!("{} · vinyl pitch", format_speed_display(speed))
    } else {
        format_speed_display(speed)
    };

    let left = row![
        icons::styled(lc::icon_gauge(), 17.0, p.ink),
        column![
            text("Playback speed")
                .size(14.5)
                .font(FONT_SEMIBOLD)
                .color(p.ink)
                .wrapping(text::Wrapping::None),
            text(speed_sub)
                .size(12.0)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(1.0)
        .width(Length::Fill),
    ]
    .spacing(9.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let speed_chips: Vec<Element<'a, UiMessage>> = SPEED_PRESETS
        .iter()
        .map(|&preset| {
            let active = (speed - preset).abs() <= SPEED_RESET_EPSILON;
            let msg = if (preset - 1.0).abs() <= SPEED_RESET_EPSILON {
                UiMessage::ResetSpeed
            } else {
                UiMessage::SetSpeed(preset)
            };
            pill_button(format_speed_display(preset), active, 10.0, p, msg)
        })
        .collect();

    let top_line: Element<'a, UiMessage> = if compact_width {
        column![
            left,
            row(speed_chips)
                .spacing(5.0)
                .width(Length::Fill)
                .wrap()
                .vertical_spacing(5.0),
        ]
        .spacing(6.0)
        .width(Length::Fill)
        .into()
    } else {
        row![
            left,
            row(speed_chips).spacing(5.0).align_y(Alignment::Center)
        ]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
    };

    let speed_slider = styled_slider(
        0.5..=2.0,
        speed,
        0.05,
        false,
        p,
        UiMessage::SetSpeed,
        Some(UiMessage::CommitSpeed),
    );

    // Permanently rendered inline beside the slider (dimmed & disabled near 1×)
    // so dragging the speed slider never causes horizontal or vertical jump.
    let pitch_group = row![
        text("Keep pitch")
            .size(12.5)
            .font(FONT_MEDIUM)
            .color(if pitch_disabled {
                p.ink2.scale_alpha(0.45)
            } else {
                p.ink2
            })
            .wrapping(text::Wrapping::None),
        toggle_switch(
            state.config.sound.keep_pitch,
            pitch_disabled,
            p,
            UiMessage::ToggleKeepPitch,
        ),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let speed_extra = row![speed_slider, pitch_group]
        .spacing(14.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    divided_section(
        p,
        0.10,
        top_pad,
        column![top_line, speed_extra]
            .spacing(if is_short { 5.0 } else { 6.0 })
            .width(Length::Fill)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Section 4 — Loop section (A–B Loop)
// ---------------------------------------------------------------------------

fn ab_loop_section<'a>(
    state: &'a UiState,
    p: Palette,
    compact_width: bool,
    top_pad: f32,
) -> Element<'a, UiMessage> {
    let loop_a = state.sound.loop_a.filter(|v| v.is_finite());
    let loop_b = state.sound.loop_b.filter(|v| v.is_finite());
    let has_loop = loop_a.is_some() || loop_b.is_some();

    let loop_sub = match (loop_a, loop_b) {
        (Some(a), Some(b)) => format!("{} to {}", clock(a), clock(b)),
        (Some(a), None) => format!("Start at {} · pick end", clock(a)),
        (None, Some(b)) => format!("End at {} · pick start", clock(b)),
        (None, None) => "Repeat any riff or chorus ([ and ])".to_owned(),
    };

    let left = row![
        icons::repeat(17.0, if has_loop { p.accent } else { p.ink }),
        column![
            text("Loop section")
                .size(14.5)
                .font(FONT_SEMIBOLD)
                .color(p.ink)
                .wrapping(text::Wrapping::None),
            text(loop_sub)
                .size(12.0)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(1.0)
        .width(Length::Fill),
    ]
    .spacing(9.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let label_a = match loop_a {
        Some(secs) => format!("A {}", clock(secs)),
        None => "Mark A".to_owned(),
    };
    let label_b = match loop_b {
        Some(secs) => format!("B {}", clock(secs)),
        None => "Mark B".to_owned(),
    };

    let mut pills: Vec<Element<'a, UiMessage>> = vec![
        pill_button(label_a, loop_a.is_some(), 10.0, p, UiMessage::LoopSetA),
        pill_button(label_b, loop_b.is_some(), 10.0, p, UiMessage::LoopSetB),
    ];

    if has_loop {
        pills.push(pill_button("Clear", false, 10.0, p, UiMessage::LoopClear));
    }

    let content: Element<'a, UiMessage> = if compact_width {
        column![
            left,
            row(pills)
                .spacing(5.0)
                .width(Length::Fill)
                .wrap()
                .vertical_spacing(5.0),
        ]
        .spacing(6.0)
        .width(Length::Fill)
        .into()
    } else {
        row![left, row(pills).spacing(5.0).align_y(Alignment::Center)]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    };

    divided_section(p, 0.10, top_pad, content)
}

// ---------------------------------------------------------------------------
// Section 5 — Sound quality
// ---------------------------------------------------------------------------

fn sound_quality_section<'a>(
    state: &'a UiState,
    p: Palette,
    compact_width: bool,
) -> Element<'a, UiMessage> {
    let selected = state.config.quality.audio;
    let subtitle = sound_quality_subtitle(state);

    let left = column![
        text("Sound quality")
            .size(14.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::None),
        text(subtitle)
            .size(12.0)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(1.0)
    .width(Length::Fill);

    let choices: Vec<Element<'a, UiMessage>> = [
        (AudioQuality::High, "High"),
        (AudioQuality::Normal, "Normal"),
        (AudioQuality::Low, "Low"),
    ]
    .into_iter()
    .map(|(quality, label)| {
        pill_button(
            label,
            selected == quality,
            10.0,
            p,
            UiMessage::SetAudioQuality(quality),
        )
    })
    .collect();

    if compact_width {
        column![
            left,
            row(choices)
                .spacing(5.0)
                .width(Length::Fill)
                .wrap()
                .vertical_spacing(5.0),
        ]
        .spacing(6.0)
        .width(Length::Fill)
        .into()
    } else {
        row![left, row(choices).spacing(5.0).align_y(Alignment::Center)]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    }
}

// ---------------------------------------------------------------------------
// Section 6 — Sleep timer
// ---------------------------------------------------------------------------

fn sleep_timer_section<'a>(
    state: &'a UiState,
    p: Palette,
    compact_width: bool,
    top_pad: f32,
) -> Element<'a, UiMessage> {
    let sleep_status = state
        .sound
        .sleep_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(state.sound.sleep_end_of_track.then_some("End of track"));
    let is_active = sleep_status.is_some();

    let mut label_col = column![
        text("Sleep timer")
            .size(14.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(1.0)
    .width(Length::Fill);

    if let Some(sub) = sleep_timer_subtitle(state, sleep_status) {
        label_col = label_col.push(
            text(sub)
                .size(12.0)
                .color(p.accent)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    let left = row![
        icons::moon(17.0, if is_active { p.accent } else { p.ink }),
        label_col,
    ]
    .spacing(9.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut pills: Vec<Element<'a, UiMessage>> = Vec::with_capacity(SLEEP_MINUTE_PRESETS.len() + 2);

    for mins in SLEEP_MINUTE_PRESETS {
        let active = sleep_minute_matches(sleep_status, mins);
        pills.push(pill_button(
            format!("{mins}m"),
            active,
            9.0,
            p,
            UiMessage::SleepSetMinutes(mins),
        ));
    }

    let end_of_track_active =
        state.sound.sleep_end_of_track || sleep_status == Some("End of track");
    pills.push(pill_button(
        "End of track",
        end_of_track_active,
        9.5,
        p,
        UiMessage::SleepSetEndOfTrack,
    ));

    if is_active {
        let cancel_pill = button(
            container(
                text("Cancel")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .center_y(Length::Fill),
        )
        .height(Length::Fixed(PILL_HEIGHT))
        .padding([0.0, 9.0])
        .style(action_pill_style(p))
        .on_press(UiMessage::SleepCancel);

        pills.push(cancel_pill.into());
    }

    let content: Element<'a, UiMessage> = if compact_width {
        column![
            left,
            row(pills)
                .spacing(5.0)
                .width(Length::Fill)
                .wrap()
                .vertical_spacing(5.0),
        ]
        .spacing(6.0)
        .width(Length::Fill)
        .into()
    } else {
        row![left, row(pills).spacing(5.0).align_y(Alignment::Center)]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    };

    divided_section(p, 0.11, top_pad, content)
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
fn format_speed_display(speed: f32) -> String {
    format_speed_label(speed).replace('x', "×")
}

#[inline]
fn is_speed_reset_visible(speed: f32) -> bool {
    (sanitize_speed(speed) - 1.0).abs() > SPEED_RESET_EPSILON
}

#[inline]
fn is_keep_pitch_disabled(speed: f32) -> bool {
    (sanitize_speed(speed) - 1.0).abs() <= KEEP_PITCH_DISABLE_EPSILON
}

fn has_non_flat_gains(gains: &[f32; 10]) -> bool {
    gains
        .iter()
        .any(|&g| g.is_finite() && g.abs() > EQ_DIRTY_EPSILON)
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

fn flat_preset_id(presets: &[EqPreset]) -> Option<&str> {
    presets
        .iter()
        .find(|preset| !has_non_flat_gains(&preset.gains))
        .map(|preset| preset.id.as_str())
}

fn format_codec_name(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("opus") || trimmed.eq_ignore_ascii_case("webm") {
        "Opus"
    } else if trimmed.eq_ignore_ascii_case("aac")
        || trimmed.eq_ignore_ascii_case("m4a")
        || trimmed.eq_ignore_ascii_case("mp4")
    {
        "AAC"
    } else if trimmed.eq_ignore_ascii_case("mp3") {
        "MP3"
    } else if trimmed.eq_ignore_ascii_case("ogg") {
        "Ogg"
    } else if trimmed.eq_ignore_ascii_case("flac") {
        "FLAC"
    } else if trimmed.is_empty() {
        "Audio"
    } else {
        trimmed
    }
}

fn sound_quality_subtitle(state: &UiState) -> String {
    let codec = state
        .player
        .stream_codec
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(format_codec_name);
    let kbps = state.player.stream_bitrate_kbps.filter(|&k| k > 0);
    let suffix = if state.player.is_local {
        " (downloaded)"
    } else {
        ""
    };

    let sound_now = codec.map(|name| match kbps {
        Some(rate) => format!("Now {name} at {rate} kbps{suffix}"),
        None => format!("Now {name}{suffix}"),
    });

    if state.config.quality.audio == AudioQuality::High && !state.account.premium {
        match sound_now {
            Some(now) => format!("High comes with YouTube Premium. {now}."),
            None => "High comes with YouTube Premium.".to_owned(),
        }
    } else {
        match sound_now {
            Some(now) => format!("{now}. A change starts with the next track."),
            None => "A change starts with the next track.".to_owned(),
        }
    }
}

fn sleep_timer_subtitle(state: &UiState, sleep_status: Option<&str>) -> Option<String> {
    if state.sound.sleep_end_of_track || sleep_status == Some("End of track") {
        return Some("Stops after this track".to_owned());
    }
    let label = sleep_status?;
    if label.eq_ignore_ascii_case("stopping shortly") {
        Some("Stopping shortly".to_owned())
    } else {
        Some(format!("Stops in {label}"))
    }
}

fn sleep_minute_matches(sleep_status: Option<&str>, mins: u32) -> bool {
    sleep_status.is_some_and(|label| {
        label == format!("{mins} min")
            || label == format!("{mins}m")
            || (mins == 60 && label == "1h")
    })
}

// ---------------------------------------------------------------------------
// Shared Chrome & Borderless Styling Helpers
// ---------------------------------------------------------------------------

fn transparent_backdrop<'a>(on_close: UiMessage) -> Element<'a, UiMessage> {
    let layer = container(space()).width(Length::Fill).height(Length::Fill);

    mouse_area(layer)
        .on_press(on_close.clone())
        .on_right_press(on_close)
        .interaction(mouse::Interaction::Idle)
        .into()
}

fn divided_section<'a>(
    p: Palette,
    hairline_alpha: f32,
    top_pad: f32,
    content: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let hairline = rule::horizontal(1.0).style(move |_| rule::Style {
        color: p.ink.scale_alpha(hairline_alpha),
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    });

    column![hairline, content]
        .spacing(top_pad)
        .width(Length::Fill)
        .into()
}

fn pill_button<'a>(
    label: impl Into<String>,
    active: bool,
    horiz_pad: f32,
    p: Palette,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    button(
        container(
            text(label.into())
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .center_y(Length::Fill),
    )
    .height(Length::Fixed(PILL_HEIGHT))
    .padding([0.0, horiz_pad])
    .style(chip_pill_style(p, active))
    .on_press(on_press)
    .into()
}

fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(5.0)
            .scroller_width(5.0)
            .margin(2.0),
    )
}

/// Invisible-at-rest floating scrollbar matching `tokens.css`: transparent while
/// idle or when content fits without scrolling, softly revealed on hover/drag.
fn invisible_at_rest_scrollable_style(
    p: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let hover_area_thumb = p.ink.scale_alpha(0.20);
    let hover_bar_thumb = p.ink.scale_alpha(0.38);
    let drag_thumb = p.ink.scale_alpha(0.50);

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
        background: Background::Color(p.raise),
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
                make_rail(Color::TRANSPARENT, is_vertical_scrollbar_disabled),
                make_rail(Color::TRANSPARENT, is_horizontal_scrollbar_disabled),
            ),
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered,
                is_vertical_scrollbar_hovered,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    if is_vertical_scrollbar_hovered {
                        hover_bar_thumb
                    } else {
                        hover_area_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_hovered {
                        hover_bar_thumb
                    } else {
                        hover_area_thumb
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
                        hover_area_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_dragged {
                        drag_thumb
                    } else {
                        hover_area_thumb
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

fn panel_card_style(p: Palette) -> container::Style {
    // Fully opaque velvet `raise` prevents crisp ghost text from underlying panes
    // bleeding through when no CSS backdrop-blur pass is present.
    let velvet_bg = Color { a: 1.0, ..p.raise };
    let whisper_rim = if p.dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.10)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.08)
    };
    let shadow = if p.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.52),
            offset: Vector::new(0.0, 18.0),
            blur_radius: 50.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.20),
            offset: Vector::new(0.0, 16.0),
            blur_radius: 44.0,
        }
    };

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(velvet_bg)),
        border: Border {
            color: whisper_rim,
            width: 1.0,
            radius: PANEL_RADIUS.into(),
        },
        shadow,
        ..container::Style::default()
    }
}

fn chip_pill_style(p: Palette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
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
                    background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.21))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.05))),
                    text_color: p.ink3.scale_alpha(0.60),
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn action_pill_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                text_color: p.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.21))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.05))),
                text_color: p.ink3.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn custom_preset_shell_style(p: Palette, is_active: bool) -> container::Style {
    let bg = if is_active {
        p.ink
    } else {
        p.ink.scale_alpha(0.09)
    };

    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    }
}

fn custom_preset_label_style(
    p: Palette,
    is_active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let fg = if is_active { p.well } else { p.ink };
    let hover_bg = if is_active {
        p.well.scale_alpha(0.10)
    } else {
        p.ink.scale_alpha(0.07)
    };
    let press_bg = if is_active {
        p.well.scale_alpha(0.16)
    } else {
        p.ink.scale_alpha(0.13)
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
                text_color: fg.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn custom_preset_delete_style(
    p: Palette,
    is_active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = if is_active {
        p.well.scale_alpha(0.18)
    } else {
        p.ink.scale_alpha(0.15)
    };
    let press_bg = if is_active {
        p.well.scale_alpha(0.26)
    } else {
        p.ink.scale_alpha(0.21)
    };
    let fg = if is_active { p.well } else { p.ink2 };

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

fn preset_name_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| {
        let base = text_input::Style {
            background: Background::Color(p.ink.scale_alpha(0.09)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 16.0.into(),
            },
            icon: p.ink3,
            placeholder: p.ink3,
            value: p.ink,
            selection,
        };

        match status {
            text_input::Status::Active => base,
            text_input::Status::Hovered => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.12)),
                ..base
            },
            text_input::Status::Focused { .. } => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.12)),
                border: Border {
                    color: p.ink.scale_alpha(0.28),
                    width: 1.0,
                    radius: 16.0.into(),
                },
                ..base
            },
            text_input::Status::Disabled => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.05)),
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
        assert_eq!(sound_panel_max_height(880.0), 706.0);
        assert_eq!(sound_panel_max_height(600.0), 426.0);
        assert_eq!(sound_panel_max_height(494.0), 320.0);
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

        assert_eq!(format_speed_display(0.75), "0.75×");
        assert_eq!(format_speed_display(1.0), "1×");
        assert_eq!(format_speed_display(1.25), "1.25×");
        assert_eq!(format_speed_display(1.5), "1.5×");
        assert_eq!(format_speed_display(2.0), "2×");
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
        assert_eq!(flat_preset_id(&presets), Some("flat"));

        let bass = presets
            .iter()
            .find(|p| p.id == "bass_boost")
            .expect("bass_boost preset");
        let mut drifted = bass.gains;
        drifted[0] += 0.01;
        assert_eq!(matching_preset_id(&presets, &drifted), Some("bass_boost"));

        let custom = [3.0, -2.0, 1.0, 0.0, 4.0, -1.0, 2.0, 0.5, -3.0, 1.5];
        assert_eq!(matching_preset_id(&presets, &custom), None);
        assert!(has_non_flat_gains(&custom));
        assert!(!has_non_flat_gains(&[0.0; 10]));
    }

    #[test]
    fn panel_surface_is_opaque_and_scrollbar_is_hidden_at_rest() {
        for dark in [true, false] {
            let p = Palette::build(Seed::DEFAULT, dark);
            let card = panel_card_style(p);
            assert_eq!(
                card.background,
                Some(Background::Color(Color { a: 1.0, ..p.raise }))
            );

            let theme = p.iced_theme();
            let sb = invisible_at_rest_scrollable_style(p)(
                &theme,
                scrollable::Status::Active {
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                sb.vertical_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );
        }
    }

    #[test]
    fn sound_quality_and_sleep_helpers_format_cleanly() {
        let mut state = UiState::default();
        state.config.quality.audio = AudioQuality::High;
        state.account.premium = true;
        state.player.stream_codec = Some("opus".into());
        state.player.stream_bitrate_kbps = Some(256);
        assert_eq!(
            sound_quality_subtitle(&state),
            "Now Opus at 256 kbps. A change starts with the next track."
        );

        state.account.premium = false;
        assert_eq!(
            sound_quality_subtitle(&state),
            "High comes with YouTube Premium. Now Opus at 256 kbps."
        );

        assert!(sleep_minute_matches(Some("30 min"), 30));
        assert!(sleep_minute_matches(Some("15m"), 15));
        assert!(sleep_minute_matches(Some("1h"), 60));
        assert!(!sleep_minute_matches(Some("30 min"), 45));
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

            // Unmatched dirty EQ curve -> Save preset + Reset action pills, narrow viewport
            state.sound.saving_preset = false;
            state.config.sound.gains = [3.5, 4.5, 2.5, 0.5, -1.0, 0.5, 2.0, 3.5, 4.0, 2.5];
            state.sound.sleep_label = Some("End of track".into());
            state.sound.sleep_end_of_track = true;
            state.viewport_w = 460.0;
            state.viewport_h = 440.0;
            assert!(sound_panel_overlay(&state).is_some());
        }
    }
}

//! The sound panel, as in Electron's `SoundPanel.vue`: equaliser, speed, loop, quality and sleep timer.

use std::borrow::Cow;

use iced::widget::{Row, button, column, container, opaque, row, scrollable, space, stack, text};
use iced::widget::{text_input, tooltip};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, border};
use ytmusic_core::{AudioQuality, EqPreset, LEVEL_BANDS, clock};

use crate::icons::{self, Icon};
use crate::state::{UiMessage, UiState};
use crate::theme::{FONT_HEADING, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::widgets::click_away::click_away;
use crate::widgets::controls::{icon_button, styled_slider, toggle_switch};
use crate::widgets::equaliser::{Equaliser, equaliser};
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::scroll_bar;
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::tip::{tip, tip_at};

pub const SOUND_PRESET_NAME_INPUT_ID: &str = "ytmusic-sound-preset-name-input";

const DOCK: f32 = 80.0;
const PILL: f32 = 32.0;
const SPEEDS: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];

type Pills<'a> = Vec<Element<'a, UiMessage>>;

/// Above the dock, while it is open.
pub fn sound_panel_overlay(state: &UiState) -> Option<Element<'_, UiMessage>> {
    if !state.sound.open {
        return None;
    }
    let p = state.shell_palette;
    let is_short = state.viewport_h <= 760.0;
    let width = (state.viewport_w - 40.0).min(560.0);
    let is_narrow = width < 520.0;
    let (side, gap, bottom) = if is_short {
        (18.0, 10.0, 14.0)
    } else {
        (20.0, 14.0, 20.0)
    };

    let close = icons::X.at(16.0, p.ink2).into();
    let close = icon_button(close, 36.0, false, p, Some(UiMessage::ToggleSoundPanel));
    let title = text("Sound").size(21.0).font(FONT_HEADING).color(p.ink);
    let title = row![title, space::horizontal(), tip(close, "Close", p)];
    let title = container(title.align_y(Alignment::Center)).padding(Padding {
        top: if is_short { 12.0 } else { 14.0 },
        right: side - 8.0,
        bottom: if is_short { 6.0 } else { 10.0 },
        left: side,
    });

    let song = state.player.track.as_ref().filter(|track| !track.is_live);
    // Another device plays the song as it is
    let here = if state.is_away() { p.faded(0.35) } else { p };
    let of_here = column![bands(state, here, is_short), even(state, here)]
        .push(speed(state, here, is_narrow))
        .push(song.map(|_| section(state, here, is_narrow)))
        .spacing(gap);
    let why = state.cast.on.as_ref().map(|device| {
        let why = format!(
            "{} plays songs as they are. These only work on this computer:",
            device.name
        );
        text(why).size(13.0).line_height(1.4).color(p.ink2)
    });
    let shield = state.is_away().then(|| {
        let all = container(space()).width(Length::Fill).height(Length::Fill);
        opaque(all)
    });
    let parts = column![]
        .push(why)
        .push(stack![of_here].push(shield))
        .push(quality(state, p, is_narrow))
        .push(sleep(state, p, is_narrow))
        .spacing(gap)
        .padding(Padding::ZERO.horizontal(side).bottom(bottom));
    let parts = smooth(
        scrollable(parts)
            .width(Length::Fill)
            .direction(scroll_bar::over())
            .style(scroll_bar::style(p)),
    );

    let card = container(column![title, parts])
        .width(width)
        .max_height((state.viewport_h - DOCK - 104.0).max(200.0))
        .clip(true);
    let glass = Frost::new(p, 22.0).tint(p.raise, 0.9).blur(28.0, 1.6);
    let card = click_away(opaque(frosted(glass, card)), UiMessage::LeavePopovers);
    let place = container(card)
        .align_right(Length::Fill)
        .align_bottom(Length::Fill)
        .padding(Padding::ZERO.right(20.0).bottom(DOCK + 32.0));
    Some(place.into())
}

/// The switch, the presets and the curve.
fn bands(state: &UiState, p: Palette, is_short: bool) -> Element<'_, UiMessage> {
    let now = &state.config.sound;
    let switch = toggle_switch(now.equaliser, false, p, UiMessage::ToggleEqualiser);
    let head = line(p, None, "Equaliser", None, false, switch);

    let is_flat = now.gains.iter().all(|gain| *gain == 0.0);
    let is_now = |preset: &EqPreset| preset.gains == now.gains;
    let presets = state.sound.presets.iter();
    let mut pills: Pills<'_> = presets
        .map(|preset| preset_pill(preset, now.equaliser && is_now(preset), p))
        .collect();
    if state.sound.saving_preset {
        pills.push(name_field(&state.sound.new_preset_name, p));
    } else if now.equaliser && !is_flat && !state.sound.presets.iter().any(is_now) {
        let save = quiet_pill(p, icons::FLOPPY_DISK, "Save preset");
        let save = save.on_press(UiMessage::StartSaveEqPreset);
        pills.push(tip(save, "Save current equaliser curve", p));
    }
    if !is_flat {
        let reset = quiet_pill(p, icons::ARROW_COUNTER_CLOCKWISE, "Reset");
        let reset = reset.on_press(UiMessage::ResetEq);
        pills.push(tip(reset, "Reset all bands to 0 dB", p));
    }

    let levels = if state.is_playing() {
        state.spectrum.bands
    } else {
        [0.0; LEVEL_BANDS]
    };
    let looks = Equaliser {
        gains: now.gains,
        is_on: now.equaliser,
        levels,
        palette: p,
    };
    let height = if is_short { 150.0 } else { 214.0 };
    let chart = equaliser(looks, height, UiMessage::SetEqBand, UiMessage::CommitEq);
    column![head, wrapped(pills), chart]
        .spacing(if is_short { 10.0 } else { 14.0 })
        .into()
}

fn preset_pill(preset: &EqPreset, is_now: bool, p: Palette) -> Element<'_, UiMessage> {
    let pick = UiMessage::ApplyEqPreset(preset.id.clone());
    let name = pill(preset.name.as_str(), is_now, p, pick);
    if !preset.custom {
        return name.into();
    }
    let ink = if is_now { p.well } else { p.ink };
    let cross = icons::X.bold().at(12.0, ink.scale_alpha(0.72));
    let away = button(container(cross).center(24.0))
        .padding(0.0)
        .style(move |_, status| {
            let is_over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: is_over.then(|| ink.scale_alpha(0.18).into()),
                border: border::rounded(12.0),
                ..button::Style::default()
            }
        })
        .on_press(UiMessage::DeleteCustomEqPreset(preset.id.clone()));
    let away = tip(away, format!("Delete {}", preset.name), p);
    let name = name
        .padding(Padding::ZERO.left(12.0).right(4.0))
        .style(move |_, _| button::Style {
            text_color: ink,
            ..button::Style::default()
        });
    container(row![name, away].align_y(Alignment::Center))
        .height(PILL)
        .padding(Padding::ZERO.right(4.0))
        .style(move |_| pill_look(p, is_now, false).into_container())
        .into()
}

fn name_field(name: &str, p: Palette) -> Element<'_, UiMessage> {
    let field = text_input("Preset name", name)
        .id(SOUND_PRESET_NAME_INPUT_ID)
        .width(132.0)
        .size(13.0)
        .line_height(text::LineHeight::Relative(1.4))
        .padding([6.9, 10.0])
        .style(move |_, _| text_input::Style {
            background: p.ink.scale_alpha(0.09).into(),
            border: border::rounded(PILL / 2.0),
            icon: p.ink2,
            placeholder: p.ink3,
            value: p.ink,
            selection: p.accent.scale_alpha(0.4),
        })
        .on_input(UiMessage::NewEqPresetNameChanged)
        .on_submit(UiMessage::ConfirmSaveEqPreset);
    let save = pill("Save", true, p, UiMessage::ConfirmSaveEqPreset);
    row![field, save].spacing(6.0).into()
}

fn even(state: &UiState, p: Palette) -> Element<'_, UiMessage> {
    let is_on = state.config.sound.even_loudness;
    let about = "Lifts quiet passages and softens loud ones.";
    let switch = toggle_switch(is_on, false, p, UiMessage::ToggleEvenLoudness);
    line(
        p,
        None,
        "Even out the volume",
        Some(about.into()),
        false,
        switch,
    )
}

fn speed(state: &UiState, p: Palette, is_narrow: bool) -> Element<'_, UiMessage> {
    let sound = &state.config.sound;
    let now = if sound.speed.is_finite() {
        sound.speed.clamp(0.5, 2.0)
    } else {
        1.0
    };
    let is_plain = (now - 1.0).abs() < 0.01;
    let mut about = format!("{}×", speed_text(now));
    if !is_plain && !sound.keep_pitch {
        about.push_str(" · vinyl pitch");
    }
    let speeds = SPEEDS.map(|speed| {
        let is_now = (now - speed).abs() < 0.01;
        let name = format!("{}×", speed_text(speed));
        pill(name, is_now, p, UiMessage::PickSpeed(speed)).into()
    });
    let head = line(
        p,
        Some(icons::SPEEDOMETER),
        "Playback speed",
        Some(about.into()),
        is_narrow,
        wrapped(speeds.into()),
    );

    let slider = styled_slider(
        0.5..=2.0,
        now,
        0.05,
        false,
        p,
        UiMessage::SetSpeed,
        Some(UiMessage::CommitSpeed),
    );
    let strength = if is_plain { 0.45 } else { 1.0 };
    let keep = text("Keep pitch").size(13.0).font(FONT_MEDIUM);
    let keep = keep.color(p.ink2.scale_alpha(strength));
    let switch = toggle_switch(sound.keep_pitch, is_plain, p, UiMessage::ToggleKeepPitch);
    let keep = row![keep, switch].spacing(8.0).align_y(Alignment::Center);
    let extra = row![slider, keep].spacing(16.0).align_y(Alignment::Center);
    ruled(p, 12.0, column![head, extra].spacing(8.0))
}

fn section(state: &UiState, p: Palette, is_narrow: bool) -> Element<'_, UiMessage> {
    let (from, to) = (state.sound.loop_a, state.sound.loop_b);
    let about = match (from, to) {
        (Some(from), Some(to)) => format!("{} to {}", clock(from), clock(to)),
        (Some(from), None) => format!("Start at {} · pick end", clock(from)),
        (None, _) => "Repeat any riff or chorus ([ and ])".to_owned(),
    };
    let named = |name: &str, at: Option<f64>| {
        at.map_or_else(
            || format!("Set {name}"),
            |at| format!("{name} {}", clock(at)),
        )
    };
    let from_pill = pill(named("A", from), from.is_some(), p, UiMessage::LoopSetA);
    let to_pill = pill(named("B", to), to.is_some(), p, UiMessage::LoopSetB);
    let mut pills = vec![
        above(from_pill, "Set loop start ([)", p),
        above(to_pill, "Set loop end (])", p),
    ];
    if from.is_some() || to.is_some() {
        let clear = pill("Clear", false, p, UiMessage::LoopClear);
        pills.push(above(clear, "Clear loop (\\)", p));
    }
    let head = line(
        p,
        Some(icons::REPEAT),
        "Loop section",
        Some(about.into()),
        is_narrow,
        wrapped(pills),
    );
    ruled(p, 12.0, head)
}

fn quality(state: &UiState, p: Palette, is_narrow: bool) -> Element<'_, UiMessage> {
    let now = state.config.quality.audio;
    let choices = [
        (AudioQuality::High, "High"),
        (AudioQuality::Normal, "Normal"),
        (AudioQuality::Low, "Low"),
    ];
    let pills = choices.map(|(quality, name)| {
        let pick = UiMessage::SetAudioQuality(quality);
        pill(name, quality == now, p, pick).into()
    });
    line(
        p,
        None,
        "Sound quality",
        Some(sound_quality_subtitle(state).into()),
        is_narrow,
        wrapped(pills.into()),
    )
}

fn sleep(state: &UiState, p: Palette, is_narrow: bool) -> Element<'_, UiMessage> {
    let sound = &state.sound;
    let name = match sound.sleep_left {
        _ if sound.sleep_end_of_track => "Stops after this track".to_owned(),
        Some(0) => "Stopping shortly".to_owned(),
        Some(1) => "Stops in 1 minute".to_owned(),
        Some(left) => format!("Stops in {left} minutes"),
        None => "Sleep timer".to_owned(),
    };
    let pills = if sound.sleep_left.is_some() || sound.sleep_end_of_track {
        vec![pill("Keep playing", false, p, UiMessage::SleepCancel).into()]
    } else {
        let times = [15, 30, 45, 60].map(|minutes| {
            let stop = UiMessage::SleepSetMinutes(minutes);
            let time = pill(format!("{minutes} min"), false, p, stop);
            above(time, format!("In {minutes} minutes"), p)
        });
        let mut pills = Vec::from(times);
        let stop = UiMessage::SleepSetEndOfTrack;
        pills.push(pill("After this track", false, p, stop).into());
        pills
    };
    let moon = Some(icons::MOON);
    ruled(
        p,
        14.0,
        line(p, moon, name, None, is_narrow, wrapped(pills)),
    )
}

// ---------------------------------------------------------------------------
// What it is made of
// ---------------------------------------------------------------------------

/// What something is, and what can be done with it, which is below where there is no room beside.
fn line<'a>(
    p: Palette,
    icon: Option<Icon>,
    name: impl Into<Cow<'a, str>>,
    about: Option<Cow<'a, str>>,
    is_narrow: bool,
    control: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let name = text(name.into())
        .size(15.0)
        .font(FONT_SEMIBOLD)
        .wrapping(text::Wrapping::None)
        .color(p.ink);
    let about = about.map(|about| text(about).size(13.0).line_height(1.4).color(p.ink2));
    let words = column![name.line_height(1.4)].push(about);
    let words = row![]
        .push(icon.map(|icon| icon.at(18.0, p.ink)))
        .push(words)
        .spacing(8.0)
        .align_y(Alignment::Center);
    let words = container(words).width(Length::Fill);
    if is_narrow {
        return column![words, control.into()].spacing(10.0).into();
    }
    row![words, control.into()]
        .spacing(16.0)
        .align_y(Alignment::Center)
        .into()
}

fn ruled<'a>(
    p: Palette,
    above: f32,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let rule = container(space()).width(Length::Fill).height(1.0);
    let rule = rule.style(move |_| container::background(p.ink.scale_alpha(0.10)));
    column![rule, content.into()].spacing(above).into()
}

fn wrapped(pills: Pills<'_>) -> Element<'_, UiMessage> {
    Row::with_children(pills)
        .spacing(6.0)
        .align_y(Alignment::Center)
        .wrap()
        .vertical_spacing(6.0)
        .into()
}

fn above<'a>(
    pill: impl Into<Element<'a, UiMessage>>,
    label: impl Into<Cow<'a, str>>,
    p: Palette,
) -> Element<'a, UiMessage> {
    tip_at(pill, label, tooltip::Position::Top, p)
}

fn pill<'a>(
    name: impl text::IntoFragment<'a>,
    is_on: bool,
    p: Palette,
    press: UiMessage,
) -> button::Button<'a, UiMessage> {
    let name = text(name)
        .size(13.0)
        .font(FONT_SEMIBOLD)
        .wrapping(text::Wrapping::None);
    button(container(name).center_y(Length::Fill))
        .height(PILL)
        .padding([0.0, 12.0])
        .style(move |_, status| {
            let is_over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            pill_look(p, is_on, is_over).into_button()
        })
        .on_press(press)
}

fn quiet_pill(p: Palette, icon: Icon, name: &str) -> button::Button<'_, UiMessage> {
    let name = text(name)
        .size(13.0)
        .font(FONT_SEMIBOLD)
        .wrapping(text::Wrapping::None);
    let name = row![icon.size(14.0), name]
        .spacing(6.0)
        .align_y(Alignment::Center);
    button(container(name).center_y(Length::Fill))
        .height(PILL)
        .padding([0.0, 12.0])
        .style(move |_, status| {
            let is_over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let look = pill_look(p, false, is_over);
            PillLook {
                ink: p.ink2,
                ..look
            }
            .into_button()
        })
}

struct PillLook {
    ink: Color,
    background: Background,
}

fn pill_look(p: Palette, is_on: bool, is_over: bool) -> PillLook {
    let (ink, background) = match (is_on, is_over) {
        (true, _) => (p.well, p.ink),
        (false, true) => (p.ink, p.ink.scale_alpha(0.15)),
        (false, false) => (p.ink, p.ink.scale_alpha(0.09)),
    };
    PillLook {
        ink,
        background: background.into(),
    }
}

impl PillLook {
    const BORDER: Border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: border::Radius {
            top_left: PILL / 2.0,
            top_right: PILL / 2.0,
            bottom_right: PILL / 2.0,
            bottom_left: PILL / 2.0,
        },
    };

    fn into_button(self) -> button::Style {
        button::Style {
            background: Some(self.background),
            text_color: self.ink,
            border: Self::BORDER,
            ..button::Style::default()
        }
    }

    fn into_container(self) -> container::Style {
        container::Style {
            background: Some(self.background),
            text_color: Some(self.ink),
            border: Self::BORDER,
            ..container::Style::default()
        }
    }
}

/// Without zeros that say nothing.
fn speed_text(speed: f32) -> String {
    format!("{}", (speed * 100.0).round() / 100.0)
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

pub(crate) fn sound_quality_subtitle(state: &UiState) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::player_dock::tests::sample_track;
    use ytmusic_core::builtin_eq_presets;

    #[test]
    fn it_builds_in_every_state() {
        let mut state = UiState::default();
        assert!(sound_panel_overlay(&state).is_none());
        state.sound.open = true;
        for (width, height) in [(1380.0, 880.0), (560.0, 420.0)] {
            state.viewport_w = width;
            state.viewport_h = height;
            assert!(sound_panel_overlay(&state).is_some());
        }
        state.player.track = Some(sample_track());
        state.sound.presets = builtin_eq_presets();
        state.sound.presets.push(EqPreset {
            id: "warm".to_owned(),
            name: "Warm".to_owned(),
            gains: [2.0; 10],
            custom: true,
        });
        state.config.sound.equaliser = true;
        state.config.sound.gains[0] = 6.0;
        state.sound.loop_a = Some(10.0);
        for (is_saving, left) in [(false, None), (true, Some(0)), (false, Some(12))] {
            state.sound.saving_preset = is_saving;
            state.sound.sleep_left = left;
            assert!(sound_panel_overlay(&state).is_some());
        }
        state.cast.on = Some(crate::overlays::devices::tests::tv());
        assert!(sound_panel_overlay(&state).is_some());
    }

    #[test]
    fn speeds_have_no_zeros_too_many() {
        let texts = [1.0, 0.75, 1.5, 1.05].map(speed_text);
        assert_eq!(texts, ["1", "0.75", "1.5", "1.05"]);
    }

    #[test]
    fn the_quality_says_what_plays() {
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
    }
}

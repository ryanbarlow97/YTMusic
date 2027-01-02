//! The miniplayer, as in Electron's `miniplayer/Index.vue`: the sleeve is the window, and the controls
//! come up over it when the pointer does. A music video goes on here.

use iced::widget::{button, column, container, image, mouse_area, pin, row, space, stack, tooltip};
use iced::{
    Alignment, Border, Color, ContentFit, Element, Gradient, Length, Padding, Radians, Shadow,
    Size, Vector, border, gradient,
};
use ytmusic_audio::VideoScreen;
use ytmusic_core::{LikeStatus, Track, best_thumbnail};

use crate::icons::{self, Icon};
use crate::root::frameless_resize_handles;
use crate::state::{UiMessage, UiState};
use crate::theme::{FONT_BOLD, FONT_HEADLINE, Palette, Seed};
use crate::views::stage::{large_cover, track_artist_line, track_cover_url};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::{SEEK_TRACK_INSET, SeekBarProps, seek_bar};
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::sleeve::{Blank, large_sleeve};
use crate::widgets::tip::tip_at;
use crate::widgets::video::{fitted, video};

/// How long the controls take to come up.
pub const COMES_UP_SECS: f32 = 0.26;
pub const SMALLEST: Size = Size::new(240.0, 92.0);

const WELL: Color = Color::from_rgb8(0x11, 0x0f, 0x10);
const WORDS: f32 = 44.0;
const CONTROLS: f32 = 42.0;
const SEEK: f32 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// The sleeve or the video fills the window.
    Sleeve,
    /// Dragged down to a strip.
    Strip,
    /// Dragged out wide.
    Wide,
}

impl Shape {
    fn of(size: Size, has_video: bool) -> Self {
        if size.height < 176.0 {
            Self::Strip
        } else if !has_video && size.width >= 400.0 && size.width / size.height >= 1.4 {
            Self::Wide
        } else {
            Self::Sleeve
        }
    }
}

/// Whether the video of the song shows in a window of this size.
pub fn shows_video(state: &UiState) -> bool {
    let (width, height) = state.miniplayer_size;
    state.shows_video() && Shape::of(Size::new(width, height), true) == Shape::Sleeve
}

pub fn miniplayer_view(state: &UiState) -> Element<'_, UiMessage> {
    let (width, height) = state.miniplayer_size;
    let size = Size::new(width.max(1.0), height.max(1.0));
    let content = match state.player.track.as_ref() {
        Some(track) => Mini::new(state, track, size).view(),
        None => nothing(state, size),
    };
    let window = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(|_| container::Style::from(WELL).color(Color::WHITE));
    let edges = frameless_resize_handles(UiMessage::MiniplayerDragResize);
    mouse_area(stack![window, edges])
        .on_press(UiMessage::MiniplayerDrag)
        .on_enter(UiMessage::MiniplayerHovered(true))
        .on_exit(UiMessage::MiniplayerHovered(false))
        .into()
}

fn nothing(state: &UiState, size: Size) -> Element<'_, UiMessage> {
    let words = clip_text("Nothing is playing")
        .size(14.0)
        .color(Color::WHITE.scale_alpha(0.72));
    let words = container(words)
        .padding([0.0, 16.0])
        .center_y(Length::Fill)
        .width(Length::Fill);
    if Shape::of(size, false) == Shape::Sleeve {
        let bottom = container(words).height(64.0);
        let bottom = container(bottom).align_bottom(Length::Fill);
        return stack![bottom, corner(state, risen(state), false)].into();
    }
    row![words, corner(state, risen(state), true)]
        .padding(6.0)
        .align_y(Alignment::Center)
        .into()
}

/// How far the controls have come up.
fn risen(state: &UiState) -> f32 {
    1.0 - (1.0 - state.miniplayer_shown.clamp(0.0, 1.0)).powi(3)
}

struct Mini<'a> {
    state: &'a UiState,
    track: &'a Track,
    size: Size,
    /// White on what is always dark.
    dark: Palette,
}

impl<'a> Mini<'a> {
    fn new(state: &'a UiState, track: &'a Track, size: Size) -> Self {
        let seed = if state.config.appearance.colour_from_artwork {
            state.track_seed
        } else {
            Seed::DEFAULT
        };
        let dark = Palette {
            ink: Color::WHITE,
            ink2: Color::WHITE.scale_alpha(0.86),
            well: WELL,
            ..Palette::forced_dark(seed)
        };
        Self {
            state,
            track,
            size,
            dark,
        }
    }

    fn view(&self) -> Element<'a, UiMessage> {
        match Shape::of(self.size, self.state.shows_video()) {
            Shape::Sleeve => self.over_the_sleeve(),
            Shape::Strip => self.strip(),
            Shape::Wide => self.wide(),
        }
    }

    fn over_the_sleeve(&self) -> Element<'a, UiMessage> {
        const SIDE: f32 = 16.0;
        const GAP: f32 = 8.0;
        let shown = risen(self.state);
        let (picture, shaded, worded) = if self.state.shows_video() {
            let (video, below) = self.video();
            // With the pointer away, the words stay only if they fit in the black below the picture
            let fit = ((below - 56.0) / 8.0).clamp(0.0, 1.0);
            (video, shown, fit.max(shown))
        } else {
            (self.sleeve(self.size, 0.0), 1.0, 1.0)
        };
        let width = (self.size.width - 2.0 * SIDE).max(1.0);
        let sheet = 56.0 + WORDS + GAP + CONTROLS + GAP + SEEK + 10.0;

        let shade = gradient::Linear::new(Radians(std::f32::consts::PI))
            .add_stop(0.0, Color::TRANSPARENT)
            .add_stop(0.62, Color::BLACK.scale_alpha(0.8 * shaded))
            .add_stop(1.0, Color::BLACK.scale_alpha(0.8 * shaded));
        let shade = container(space())
            .width(Length::Fill)
            .height(sheet)
            .style(move |_| container::background(Gradient::Linear(shade)));
        let shade = container(shade).align_bottom(Length::Fill);

        let place = |content: Element<'a, UiMessage>, y: f32| pin(content).x(SIDE).y(y);
        let top = self.size.height - sheet + 56.0;
        // They make way for the controls
        let words = self.words(17.0, 14.0, 1, worded);
        let words = container(words).width(width).height(WORDS);
        let words = place(words.into(), top + 68.0 * (1.0 - shown));
        let mut layers = stack![picture, shade, words];
        if shown > 0.0 {
            let below = 14.0 * (1.0 - shown);
            let transport = self.transport(shown, true, 36.0, CONTROLS, None);
            let transport = container(transport).width(width);
            let under = top + WORDS + GAP + below;
            layers = layers.push(place(transport.into(), under));
            let seek = container(self.seek(shown)).width(width + 2.0 * SEEK_TRACK_INSET);
            let seek = pin(seek).x(SIDE - SEEK_TRACK_INSET);
            layers = layers.push(seek.y(under + CONTROLS + GAP));
        }
        layers.push(corner(self.state, shown, false)).into()
    }

    fn strip(&self) -> Element<'a, UiMessage> {
        let Size { width, height } = self.size;
        let is_narrow = width <= 280.0;
        let mut parts = row![]
            .spacing(10.0 - SEEK_TRACK_INSET)
            .align_y(Alignment::Center);
        if !is_narrow {
            let side = (height - 16.0).min(width * 0.24).min(112.0);
            parts = parts.push(self.sleeve(Size::new(side, side), 10.0));
        }
        let (step, play) = if is_narrow {
            (32.0, 36.0)
        } else {
            (36.0, 42.0)
        };
        let line = row![
            container(self.words(15.0, 13.0, 1, 1.0)).width(Length::Fill),
            self.transport(1.0, false, step, play, Some(2.0)),
        ];
        let line = line
            .spacing(8.0)
            .padding([0.0, SEEK_TRACK_INSET])
            .align_y(Alignment::Center);
        parts = parts.push(column![line, self.seek(1.0)].spacing(2.0));
        parts = parts.push(corner(self.state, risen(self.state), true));
        let parts = container(parts)
            .padding(Padding::from(6.0).left(8.0))
            .center_y(Length::Fill);
        stack![self.light(), parts].into()
    }

    fn wide(&self) -> Element<'a, UiMessage> {
        let Size { width, height } = self.size;
        let side = (height - 36.0).min(width * 0.42 - 24.0);
        let sleeve = self.sleeve(Size::new(side, side), 14.0);
        let sleeve = [(18.0, 50.0, 0.5), (4.0, 14.0, 0.3)].into_iter().fold(
            sleeve,
            |sleeve, (below, blur, strength)| {
                container(sleeve)
                    .style(move |_| container::Style {
                        border: border::rounded(14.0),
                        shadow: Shadow {
                            color: Color::BLACK.scale_alpha(strength),
                            offset: Vector::new(0.0, below),
                            blur_radius: blur,
                        },
                        ..container::Style::default()
                    })
                    .into()
            },
        );
        let gap = (width * 0.01).clamp(2.0, 8.0);
        let beside = |content| container(content).padding([0.0, SEEK_TRACK_INSET]);
        let sheet = column![
            beside(self.words((width * 0.044).clamp(18.0, 38.0), 14.5, 2, 1.0)),
            beside(self.transport(1.0, true, 36.0, CONTROLS, Some(gap))),
            self.seek(1.0),
        ];
        let sheet = sheet.spacing((height * 0.02).clamp(6.0, 14.0));
        let parts = row![sleeve, sheet]
            .spacing((width * 0.03).clamp(14.0, 24.0) - SEEK_TRACK_INSET)
            .align_y(Alignment::Center);
        let parts = container(parts)
            .padding(Padding::from(18.0).right(22.0 - SEEK_TRACK_INSET))
            .center_y(Length::Fill);
        let corner = corner(self.state, risen(self.state), false);
        stack![self.light(), parts, corner].into()
    }

    /// The video on black, or the sleeve in its place until it is there, and how much is free below it.
    fn video(&self) -> (Element<'a, UiMessage>, f32) {
        let screen = self.state.video.as_ref();
        let shape = screen.and_then(VideoScreen::shape);
        let room = fitted(self.size, shape.unwrap_or(16.0 / 9.0));
        let picture = match screen {
            Some(screen) => video(screen, self.size, 0.0),
            None => container(self.sleeve(room, 0.0))
                .center(Length::Fill)
                .style(|_| container::background(Color::BLACK))
                .into(),
        };
        (picture, (self.size.height - room.height) / 2.0)
    }

    fn sleeve(&self, size: Size, radius: f32) -> Element<'a, UiMessage> {
        let images = &self.state.images;
        large_sleeve(
            large_cover(self.track).as_deref(),
            track_cover_url(self.track, images),
            size,
            border::radius(radius),
            images,
            Blank::ON_BLACK,
        )
    }

    /// What the sleeve throws on the window behind it.
    fn light(&self) -> Element<'a, UiMessage> {
        let images = &self.state.images;
        let of_sleeve = self.state.current_ambient_url.as_deref();
        let of_sleeve = of_sleeve.or_else(|| best_thumbnail(&self.track.thumbnails, 320));
        let light = of_sleeve
            .filter(|_| self.state.config.appearance.colour_from_artwork)
            .and_then(|url| images.ambient_room(url, true));
        let shade = container(space())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::background(Color::BLACK.scale_alpha(0.34)));
        let light = light.map(|light| {
            image(light)
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Cover)
                .opacity(0.6_f32)
        });
        stack![space().width(Length::Fill).height(Length::Fill)]
            .push(light)
            .push(shade)
            .into()
    }

    fn words(&self, title: f32, by: f32, lines: u8, strength: f32) -> Element<'a, UiMessage> {
        let (font, line_height) = if lines > 1 {
            (FONT_HEADLINE, 1.08)
        } else {
            (FONT_BOLD, 1.4)
        };
        let name = clip_text(self.track.title.as_str())
            .size(title)
            .line_height(line_height)
            .font(font)
            .lines(lines)
            .color(Color::WHITE.scale_alpha(strength));
        let by = clip_text(track_artist_line(self.track))
            .size(by)
            .line_height(1.4)
            .color(Color::WHITE.scale_alpha(0.72 * strength));
        let gap = if lines > 1 { 4.0 } else { 0.0 };
        column![name, by].spacing(gap).into()
    }

    /// The buttons next to each other, or as far apart as there is room for.
    fn transport(
        &self,
        strength: f32,
        has_all: bool,
        side: f32,
        play: f32,
        gap: Option<f32>,
    ) -> Element<'a, UiMessage> {
        let state = self.state;
        let rated = state.effective_like(&self.track.id, self.track.like_status);
        let liked = rated == LikeStatus::Like;
        let step = |icon: Icon, label, is_on, action| {
            small_button(icon, 20.0, side, label, is_on, self.dark, strength, action)
        };
        let is_playing = state.is_playing();
        let glyph = Color::BLACK.scale_alpha(strength);
        let disc = button(container(icons::play_or_pause(is_playing, 20.0, glyph)).center(play))
            .padding(0.0)
            .on_press(UiMessage::TogglePlayPause)
            .style(move |_, status| {
                let shade = match status {
                    button::Status::Pressed => 0.86,
                    button::Status::Hovered => 1.0,
                    _ => 0.96,
                };
                button::Style {
                    background: Some(Color::WHITE.scale_alpha(shade * strength).into()),
                    border: border::rounded(play / 2.0),
                    ..button::Style::default()
                }
            });
        let label = if is_playing { "Pause" } else { "Play" };
        let disc = tip_at(disc, label, tooltip::Position::Top, self.dark);

        let heart = icons::HEART.fill_if(liked);
        let (speaker, mute) = if state.player.muted {
            (icons::SPEAKER_X, "Unmute")
        } else {
            (icons::SPEAKER_HIGH, "Mute")
        };
        let like = if liked { "Remove like" } else { "Like" };
        let like = step(heart, like, liked, UiMessage::ToggleLikeCurrent);
        let mute = step(speaker, mute, false, UiMessage::ToggleMute);
        let previous = step(
            icons::SKIP_BACK.fill(),
            "Previous",
            false,
            UiMessage::PreviousTrack,
        );
        let next = step(
            icons::SKIP_FORWARD.fill(),
            "Next",
            false,
            UiMessage::NextTrack,
        );

        let buttons = if has_all {
            vec![like, previous, disc, next, mute]
        } else {
            vec![previous, disc, next]
        };
        let mut line = row![].align_y(Alignment::Center);
        if let Some(gap) = gap {
            return line.extend(buttons).spacing(gap).into();
        }
        for (place, button) in buttons.into_iter().enumerate() {
            if place > 0 {
                line = line.push(space::horizontal());
            }
            line = line.push(button);
        }
        line.into()
    }

    fn seek(&self, strength: f32) -> Element<'a, UiMessage> {
        let state = self.state;
        let known = state.player.duration_secs;
        let length = if known.is_finite() && known > 0.0 {
            known
        } else {
            f64::from(self.track.duration_seconds)
        };
        let is_live = self.track.is_live;
        let bar = SeekBarProps {
            position_secs: if is_live {
                0.0
            } else {
                state.effective_position()
            },
            duration_secs: if is_live { 0.0 } else { length },
            disabled: is_live || length <= 0.0,
            loop_a: None,
            loop_b: None,
            left_out: &state.player.left_out,
            show_hover_time: true,
            height: SEEK,
            palette: self.dark.faded(strength),
        };
        seek_bar(bar, UiMessage::ScrubPreview, UiMessage::SeekCommit)
    }
}

/// The way back to the full window, and whether this one stays on top.
fn corner(state: &UiState, shown: f32, is_upright: bool) -> Element<'_, UiMessage> {
    let dark = Palette {
        ink: Color::WHITE,
        ink2: Color::WHITE.scale_alpha(0.86),
        ..Palette::forced_dark(state.track_seed)
    };
    let is_pinned = state.config.window.mini_always_on_top;
    let pin = (!state.is_wayland).then(|| {
        let icon = icons::PUSH_PIN.fill_if(is_pinned);
        let label = if is_pinned {
            "Unpin from top"
        } else {
            "Keep on top"
        };
        let action = UiMessage::ToggleMiniplayerAlwaysOnTop;
        small_button(icon, 16.0, 30.0, label, is_pinned, dark, shown, action)
    });
    let back = small_button(
        icons::CORNERS_OUT,
        16.0,
        30.0,
        "Back to the full window (Esc)",
        false,
        dark,
        shown,
        UiMessage::ToggleMiniplayer,
    );
    if is_upright {
        return column![].push(pin).push(back).spacing(2.0).into();
    }
    if shown <= 0.0 {
        return space().into();
    }
    let glass = Frost::new(dark, 12.0)
        .tint(Color::BLACK, 0.42 * shown)
        .blur(14.0 * shown, 1.0)
        .flat();
    let buttons = row![].push(pin).push(back).spacing(2.0);
    container(frosted(glass, container(buttons).padding(2.0)))
        .padding(6.0)
        .align_right(Length::Fill)
        .into()
}

#[allow(clippy::too_many_arguments)]
fn small_button<'a>(
    icon: Icon,
    size: f32,
    side: f32,
    label: &'static str,
    is_on: bool,
    dark: Palette,
    strength: f32,
    action: UiMessage,
) -> Element<'a, UiMessage> {
    let button = button(container(icon.size(size)).center(side))
        .padding(0.0)
        .on_press(action)
        .style(move |_, status| {
            let (colour, wash) = match status {
                button::Status::Hovered => (dark.ink, 0.14),
                button::Status::Pressed => (dark.ink, 0.22),
                _ => (dark.ink2, 0.0),
            };
            let colour = if is_on { dark.accent } else { colour };
            button::Style {
                background: Some(Color::WHITE.scale_alpha(wash * strength).into()),
                text_color: colour.scale_alpha(strength),
                border: Border::default().rounded(side / 2.0),
                ..button::Style::default()
            }
        });
    tip_at(button, label, tooltip::Position::Bottom, dark)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::player_dock::tests::sample_track;
    use ytmusic_core::VideoType;

    #[test]
    fn the_shape_follows_the_window() {
        let of = |width, height| Shape::of(Size::new(width, height), false);
        assert_eq!(of(320.0, 320.0), Shape::Sleeve);
        assert_eq!(of(240.0, 92.0), Shape::Strip);
        assert_eq!(of(900.0, 175.0), Shape::Strip);
        assert_eq!(of(640.0, 360.0), Shape::Wide);
        assert_eq!(of(400.0, 380.0), Shape::Sleeve);
        // A video takes all of it, unless it is only a strip
        let with_video = |width, height| Shape::of(Size::new(width, height), true);
        assert_eq!(with_video(640.0, 360.0), Shape::Sleeve);
        assert_eq!(with_video(900.0, 175.0), Shape::Strip);
    }

    #[test]
    fn every_shape_builds_with_and_without_a_song() {
        let mut state = UiState::default();
        let mut watched = sample_track();
        watched.video_type = VideoType::MusicVideo;
        state.video = Some(VideoScreen::still(4, 2, vec![128; 12]));
        for track in [None, Some(sample_track()), Some(watched)] {
            state.player.track = track;
            for size in [(320.0, 320.0), (240.0, 92.0), (640.0, 360.0)] {
                state.miniplayer_size = size;
                for shown in [0.0, 0.4, 1.0] {
                    state.miniplayer_shown = shown;
                    let _ = miniplayer_view(&state);
                }
            }
        }
    }
}

//! The full screen player, as in Electron's `Stage.vue`: the sleeve, a record or the video on the left, the
//! lyrics or the names on the right, and bars at the top and the bottom that go when nobody touches the
//! pointer. It is dark in light mode too.

use std::time::{Duration, Instant};

use iced::advanced::widget::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::border;
use iced::widget::{
    MouseArea, Stack, button, column, container, mouse_area, opaque, rich_text, row, space, span,
    stack, text, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Point, Rectangle,
    Renderer, Shadow, Size, Theme, Vector, mouse,
};
use ytmusic_core::{
    BrowseTarget, LikeStatus, Link, QueueItem, RepeatMode, Track, VideoQuality, best_thumbnail,
    clock, sized_picture,
};

use crate::icons::{self, Icon};
use crate::image_cache::ImageCache;
use crate::shaders::{FlowShader, flow_widget_with_grids};
use crate::shell::player_dock::{play_hint, repeat_hint};
use crate::shell::side_panel::{lyrics_pane, queue_list};
use crate::state::{UiMessage, UiState};
use crate::theme::{FONT_BOLD, FONT_REGULAR, FONT_SEMIBOLD, Palette};
use crate::widgets;
use crate::widgets::canvas::{LABEL_SHARE, RECORD_SHARE, RecordPlayer, record_player};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::{
    SEEK_TRACK_INSET, SeekBarProps, dock_play_button, icon_button, seek_bar,
};
use crate::widgets::crossing::Look;
use crate::widgets::fit_title::{fit_title, fitted_height};
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::pointer_moves::pointer_moves;
use crate::widgets::sleeve::{Blank, large_sleeve, turned_sleeve};
use crate::widgets::slide::sliding;
use crate::widgets::tip::{tip, tip_at};

const TOP_BAR_HEIGHT: f32 = 56.0;
const BOTTOM_BAR_HEIGHT: f32 = 146.0;
/// What the bottom bar grows by when its buttons take two rows.
const SECOND_ROW: f32 = 54.0;
/// And by this when the sizes of the video are there to choose from.
const SIZES_ROW: f32 = 48.0;
const QUEUE_DRAWER_WIDTH: f32 = 360.0;
const BUTTON: f32 = 42.0;
/// How far the icon of a button is from its edge, to line it up with what is above.
const BUTTON_REACH: f32 = 7.0;
/// How far below the sleeve, how blurred and how strong its shadows are.
const SHADOWS: [[f32; 3]; 2] = [[40.0, 110.0, 0.55], [6.0, 22.0, 0.35]];
/// The size that the sleeve is asked for in.
const LARGE: u32 = 1200;

const DOUBLE_CLICK_MAX_INTERVAL: Duration = Duration::from_millis(360);
const DOUBLE_CLICK_MAX_DISTANCE: f32 = 6.0;

/// How the window is divided.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    width: f32,
    height: f32,
    pad: f32,
    /// The names go below the sleeve, and lyrics in its place.
    stacked: bool,
    /// The buttons at the bottom take two rows.
    two_rows: bool,
    body: Size,
    left: f32,
    right: f32,
}

impl Plan {
    fn new(width: f32, height: f32) -> Self {
        let width = sanitize_dim(width, 1280.0);
        let height = sanitize_dim(height, 800.0);
        let pad = (width * 0.04).clamp(24.0, 72.0);
        let stacked = width <= 820.0;
        let two_rows = width <= 880.0;
        let bars = TOP_BAR_HEIGHT + BOTTOM_BAR_HEIGHT + if two_rows { SECOND_ROW } else { 0.0 };
        let body = Size::new((width - pad * 2.0).max(1.0), (height - bars).max(1.0));
        let (left, right) = if stacked {
            (body.width, body.width)
        } else {
            ((body.width - pad) * 0.46, (body.width - pad) * 0.54)
        };
        Self {
            width,
            height,
            pad,
            stacked,
            two_rows,
            body,
            left,
            right,
        }
    }

    fn title_height(self) -> f32 {
        if self.stacked {
            (self.height * 0.2).round().clamp(88.0, 160.0)
        } else {
            ((self.height - 260.0) * 0.55).round().clamp(120.0, 320.0)
        }
    }

    fn artist_size(self) -> f32 {
        (self.width * 0.021).clamp(20.0, 32.0)
    }

    fn album_size(self) -> f32 {
        (self.width * 0.015).clamp(16.0, 22.0)
    }
}

pub fn stage_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let dark = Palette::forced_dark(state.track_seed);
    let mut plan = Plan::new(state.viewport_w, state.viewport_h);
    if state.stage.choosing && state.stage_watching() {
        plan.body.height = (plan.body.height - SIZES_ROW).max(1.0);
    }
    if state.stage_watching() || (plan.stacked && state.stage_words()) {
        state.stage.crossing.no_sleeve_on_stage();
    }
    let resting = state.stage.resting;

    let room = flow_widget_with_grids(
        FlowShader {
            colors_a: state.stage.prev_glow,
            colors_b: state.stage.target_glow,
            blend: state.stage.glow_blend,
            time: state.anim_time,
            bass: state.spectrum.kick,
            energy: state.spectrum.rms,
            dark: true,
        },
        state.stage.prev_flow_grid,
        state.stage.target_flow_grid,
    );

    let mut layers: Stack<'a, UiMessage> = stack![room];
    if let Some(track) = state.player.track.as_ref() {
        // Left alone on the whole screen, the video takes all of it
        layers = layers.push(if state.stage_watching() && resting && state.stage.full {
            container(video(state, track, Size::new(plan.width, plan.height), 0.0))
                .center(Length::Fill)
                .style(|_| container::background(Color::BLACK))
                .into()
        } else {
            let parts = column![
                top_bar(state, dark),
                body(state, track, dark, plan),
                bottom_bar(state, track, dark, plan),
            ];
            Element::from(parts.width(Length::Fill).height(Length::Fill))
        });
    } else {
        layers = layers.push(top_bar(state, dark));
    }
    if state.stage.queue.is_there() && !state.stage_watching() {
        layers = layers.push(sliding(queue_drawer(state, dark, plan), state.stage.queue));
    } else if resting {
        let still = mouse_area(space().width(Length::Fill).height(Length::Fill))
            .interaction(mouse::Interaction::Hidden);
        layers = layers.push(if state.stage_watching() {
            on_video(still)
        } else {
            still
        });
    }
    pointer_moves(
        layers.width(Length::Fill).height(Length::Fill),
        UiMessage::StagePointerActivity,
    )
}

// ---------------------------------------------------------------------------
// The bar at the top
// ---------------------------------------------------------------------------

fn top_bar<'a>(state: &'a UiState, dark: Palette) -> Element<'a, UiMessage> {
    let there = state.stage.bars;
    let chrome = dim_palette(dark, there);
    let close = tip(
        stage_borderless_icon_button(
            icons::CARET_DOWN.bold().size(22.0).into(),
            BUTTON,
            false,
            chrome,
            there,
            Some(UiMessage::OpenStage(false)),
        ),
        "Close (Esc)",
        dark,
    );

    let window_button = |icon: Icon, size: f32, message: UiMessage| {
        let icon = icon.size(size).into();
        stage_borderless_icon_button(icon, 34.0, false, chrome, there, Some(message))
    };
    let window = row![
        window_button(icons::MINUS, 15.0, UiMessage::WindowMinimize),
        window_button(
            if state.window_maximized {
                icons::COPY_SIMPLE
            } else {
                icons::SQUARE
            },
            13.0,
            UiMessage::WindowToggleMaximize,
        ),
        stage_window_close_button(chrome, there),
    ]
    .spacing(4.0);
    let window: Element<'a, UiMessage> = if state.stage.full {
        space().into()
    } else {
        window.into()
    };

    let bar = StageTopBar::new(
        close,
        window,
        16.0,
        Some(UiMessage::WindowDrag),
        Some(UiMessage::WindowToggleMaximize),
        Some(UiMessage::WindowShowSystemMenu),
    );
    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(TOP_BAR_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 14.0,
        })
        .into()
}

fn stage_window_close_button<'a>(chrome: Palette, alpha_scale: f32) -> Element<'a, UiMessage> {
    let s = sanitize_unit(alpha_scale);
    button(container(icons::X.at(15.0, chrome.ink2)).center(Length::Fill))
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(34.0))
        .padding(0.0)
        .on_press(UiMessage::WindowClose)
        .style(move |_theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(999.0),
            };
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: chrome.ink2,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(chrome.danger.scale_alpha(0.22 * s))),
                    text_color: chrome.danger,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(chrome.danger.scale_alpha(0.32 * s))),
                    text_color: chrome.danger,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: chrome.ink2.scale_alpha(0.32),
                    border,
                    ..button::Style::default()
                },
            }
        })
        .into()
}

fn stage_borderless_icon_button<'a>(
    icon: Element<'a, UiMessage>,
    size: f32,
    active: bool,
    chrome: Palette,
    alpha_scale: f32,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(0.0)
        .on_press_maybe(on_press)
        .style(stage_whisper_button_style(chrome, active, alpha_scale))
        .into()
}

// ---------------------------------------------------------------------------
// What is playing
// ---------------------------------------------------------------------------

fn body<'a>(
    state: &'a UiState,
    track: &'a Track,
    dark: Palette,
    plan: Plan,
) -> Element<'a, UiMessage> {
    let Size { width, height } = plan.body;
    let parts: Element<'a, UiMessage> = if state.stage_watching() {
        let fit = Size::new(
            width.min(height * 16.0 / 9.0),
            height.min(width * 9.0 / 16.0),
        );
        container(video(state, track, fit, 18.0))
            .center(Length::Fill)
            .into()
    } else if state.stage_words() {
        let words = container(lyrics_pane(state, dark, true))
            .width(Length::Fixed(plan.right))
            .height(Length::Fill);
        if plan.stacked {
            words.into()
        } else {
            row![
                artwork(state, track, dark, Size::new(plan.left, height)),
                words
            ]
            .spacing(plan.pad)
            .into()
        }
    } else if plan.stacked {
        let names_height = fitted_height(&track.title, plan.right, plan.title_height(), 118.0, 3)
            + 22.0
            + (plan.artist_size() + plan.album_size()) * 1.4;
        let room = Size::new(plan.left, (height - names_height - 20.0).max(1.0));
        column![artwork(state, track, dark, room), names(track, dark, plan)]
            .spacing(20.0)
            .into()
    } else {
        row![
            artwork(state, track, dark, Size::new(plan.left, height)),
            container(names(track, dark, plan)).center_y(Length::Fill),
        ]
        .spacing(plan.pad)
        .into()
    };
    container(parts)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([0.0, plan.pad])
        .into()
}

/// The sleeve or the record, in the middle of its half.
fn artwork<'a>(
    state: &'a UiState,
    track: &'a Track,
    dark: Palette,
    room: Size,
) -> Element<'a, UiMessage> {
    let small = track_cover_url(track, &state.images);
    let picture = if state.config.appearance.record {
        let side = room.width.min(room.height).min(860.0).round();
        record(state, small, side, dark)
    } else {
        let side = room.width.min(room.height * 0.96).min(760.0).round();
        let large = large_cover(track);
        let sleeve = large_sleeve(
            large.as_deref(),
            small,
            Size::new(side, side),
            border::radius(20.0),
            &state.images,
            Blank::ON_BLACK,
        );
        let shadow = |content: Element<'a, UiMessage>, [below, blur, strength]: [f32; 3]| {
            container(content)
                .style(move |_| shadow_style(20.0, below, blur, strength))
                .into()
        };
        let sleeve = SHADOWS.into_iter().rev().fold(sleeve, shadow);
        let look = Look {
            picture: large
                .and_then(|url| {
                    let ready = state.images.get_ready(&url).map(|(picture, _)| picture);
                    ready.or_else(|| state.images.stand_in(&url))
                })
                .or_else(|| Some(state.images.get_ready(small?)?.0)),
            radius: 20.0,
            angle: 0.0,
            shadows: &SHADOWS,
        };
        state.stage.crossing.sleeve_on_stage(sleeve, look)
    };
    container(picture)
        .center_x(Length::Fixed(room.width))
        .center_y(Length::Fixed(room.height))
        .into()
}

fn shadow_style(radius: f32, below: f32, blur: f32, strength: f32) -> container::Style {
    container::Style {
        border: border::rounded(radius),
        shadow: Shadow {
            color: Color::BLACK.scale_alpha(strength),
            offset: Vector::new(0.0, below),
            blur_radius: blur,
        },
        ..container::Style::default()
    }
}

/// The address of the sleeve at the size that is shown here.
pub fn large_cover(track: &Track) -> Option<String> {
    best_thumbnail(&track.thumbnails, 0)
        .map(|url| sized_picture(url, LARGE))
        .or_else(|| track.local_cover_path.clone())
}

fn record<'a>(
    state: &'a UiState,
    label: Option<&str>,
    side: f32,
    dark: Palette,
) -> Element<'a, UiMessage> {
    fn round<'a>(content: Element<'a, UiMessage>, side: f32) -> Element<'a, UiMessage> {
        container(content).center(Length::Fixed(side)).into()
    }
    let disc = side * RECORD_SHARE;
    let shadow = container(space())
        .width(Length::Fixed(disc))
        .height(Length::Fixed(disc))
        .style(move |_| shadow_style(disc / 2.0, 34.0, 90.0, 0.55));
    let music = RecordPlayer {
        spectrum: state.spectrum,
        playing: state.is_playing(),
        accent: dark.accent,
    };
    let angle = state.stage.record_angle;
    let look = Look {
        picture: label
            .and_then(|url| state.images.get_ready(url))
            .map(|(picture, _)| picture),
        radius: disc * LABEL_SHARE / 2.0,
        angle,
        shadows: &[],
    };
    let label = turned_sleeve(label, disc * LABEL_SHARE, angle, &state.images);
    let label = state.stage.crossing.sleeve_on_stage(label, look);
    let pin = disc * 0.022 + 4.0;
    let pin = container(space())
        .width(Length::Fixed(pin))
        .height(Length::Fixed(pin))
        .style(move |_| container::Style {
            background: Some(Color::from_rgb8(0x0a, 0x09, 0x09).into()),
            border: border::rounded(pin / 2.0)
                .color(Color::WHITE.scale_alpha(0.22))
                .width(2.0),
            ..container::Style::default()
        });
    stack![
        round(shadow.into(), side),
        record_player(music, side),
        round(label, side),
        round(pin.into(), side),
    ]
    .into()
}

/// The video, or the picture that stands for it until it is there.
fn video<'a>(
    state: &'a UiState,
    track: &'a Track,
    size: Size,
    radius: f32,
) -> Element<'a, UiMessage> {
    let picture = match &state.video {
        Some(screen) => widgets::video::video(screen, size, radius),
        None => large_sleeve(
            large_cover(track).as_deref(),
            track_cover_url(track, &state.images),
            size,
            border::radius(radius),
            &state.images,
            Blank::ON_BLACK,
        ),
    };
    on_video(mouse_area(picture).interaction(mouse::Interaction::Pointer)).into()
}

/// A click on the video stops and starts it, two fill the screen with it.
fn on_video(area: MouseArea<'_, UiMessage>) -> MouseArea<'_, UiMessage> {
    area.on_press(UiMessage::StagePressVideo)
        .on_double_click(UiMessage::StageDoublePressVideo)
}

/// Title, artists and album, where there are no lyrics.
fn names<'a>(track: &'a Track, dark: Palette, plan: Plan) -> Element<'a, UiMessage> {
    let title = fit_title(
        &track.title,
        plan.right,
        plan.title_height(),
        118.0,
        3,
        Color::WHITE,
    );
    let mut names = column![title, space().height(18.0)].width(Length::Fixed(plan.right));
    names = names.push(if track.artists.is_empty() {
        links(
            [(track.author.as_str(), None)].into_iter(),
            plan.artist_size(),
            FONT_SEMIBOLD,
            Color::WHITE,
        )
    } else {
        links(
            track.artists.iter().map(name_and_page),
            plan.artist_size(),
            FONT_SEMIBOLD,
            Color::WHITE,
        )
    });
    if let Some(album) = &track.album {
        names = names.push(space().height(4.0)).push(links(
            [name_and_page(album)].into_iter(),
            plan.album_size(),
            FONT_REGULAR,
            dark.ink2,
        ));
    }
    names.into()
}

fn name_and_page(link: &Link) -> (&str, Option<BrowseTarget>) {
    (link.text.as_str(), link.browse.clone())
}

/// Names with commas between them. Those with a page of their own open it, and are underlined under the pointer.
fn links<'a>(
    names: impl Iterator<Item = (&'a str, Option<BrowseTarget>)>,
    size: f32,
    font: Font,
    color: Color,
) -> Element<'a, UiMessage> {
    let mut parts = Vec::new();
    for (name, page) in names.filter(|(name, _)| !name.trim().is_empty()) {
        if !parts.is_empty() {
            parts.push(span(", "));
        }
        parts.push(span(name).link_maybe(page));
    }
    rich_text(parts)
        .on_link_click(UiMessage::OpenBrowse)
        .size(size)
        .font(font)
        .line_height(1.4)
        .color(color)
        .into()
}

// ---------------------------------------------------------------------------
// The bar at the bottom
// ---------------------------------------------------------------------------

fn bottom_bar<'a>(
    state: &'a UiState,
    track: &'a Track,
    dark: Palette,
    plan: Plan,
) -> Element<'a, UiMessage> {
    let there = state.stage.bars;
    let chrome = dim_palette(dark, there);
    let button = |icon: Icon, size: f32, on: bool, name: &'static str, message: UiMessage| {
        let icon = icon.size(size).into();
        let button = stage_borderless_icon_button(icon, BUTTON, on, chrome, there, Some(message));
        tip_at(button, name, tooltip::Position::Top, dark)
    };

    let seek = seek_bar(
        SeekBarProps {
            position_secs: if track.is_live {
                0.0
            } else {
                state.effective_position()
            },
            duration_secs: if track.is_live {
                0.0
            } else {
                state.player.duration_secs
            },
            disabled: track.is_live,
            loop_a: state.sound.loop_a.filter(|_| !track.is_live),
            loop_b: state.sound.loop_b.filter(|_| !track.is_live),
            left_out: &state.player.left_out,
            show_hover_time: !state.stage.resting && !track.is_live,
            height: 20.0,
            palette: chrome,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    );

    let repeat = state.player.repeat;
    let transport = row![
        button(
            icons::SHUFFLE,
            22.0,
            state.player.shuffle,
            "Shuffle (S)",
            UiMessage::ToggleShuffle
        ),
        button(
            icons::SKIP_BACK.fill(),
            26.0,
            false,
            "Previous (Ctrl+Left)",
            UiMessage::PreviousTrack
        ),
        container(tip_at(
            dock_play_button(
                state.is_playing(),
                state.is_waiting(),
                64.0,
                chrome,
                Some(UiMessage::TogglePlayPause),
            ),
            play_hint(state),
            tooltip::Position::Top,
            dark
        ))
        .padding([0.0, 6.0]),
        button(
            icons::SKIP_FORWARD.fill(),
            26.0,
            false,
            "Next (Ctrl+Right)",
            UiMessage::NextTrack
        ),
        button(
            if repeat == RepeatMode::One {
                icons::REPEAT_ONCE
            } else {
                icons::REPEAT
            },
            22.0,
            repeat != RepeatMode::None,
            repeat_hint(state),
            UiMessage::CycleRepeat,
        ),
    ]
    .spacing(10.0)
    .align_y(Alignment::Center);

    let liked = state.effective_like(&track.id, track.like_status) == LikeStatus::Like;
    let like = button(
        icons::HEART.fill_if(liked),
        24.0,
        liked,
        if liked {
            "Remove like (Alt+L)"
        } else {
            "Like (Alt+L)"
        },
        UiMessage::ToggleLikeCurrent,
    );
    let about = container(
        row![like, about(state, track, chrome)]
            .spacing(10.0)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill);

    let watching = state.stage_watching();
    let words = state.stage_words();
    let mut tools = row![]
        .spacing(10.0)
        .padding(Padding::ZERO.right(BUTTON_REACH))
        .align_y(Alignment::Center);
    let following = state
        .player
        .current_index
        .and_then(|now| state.player.queue.get(now + 1));
    if let Some(next) = following.filter(|_| !plan.two_rows && there > 0.0) {
        tools = tools.push(
            container(next_up(next, watching, chrome))
                .align_right(Length::Fill)
                .padding(Padding::ZERO.right(8.0)),
        );
    }
    if !watching {
        tools = tools
            .push(button(
                icons::QUEUE,
                22.0,
                state.stage.queue.is_wanted(),
                if state.stage.queue.is_wanted() {
                    "Hide queue"
                } else {
                    "Up next"
                },
                UiMessage::StageToggleQueueDrawer,
            ))
            .push(button(
                icons::VINYL_RECORD,
                22.0,
                state.config.appearance.record,
                if state.config.appearance.record {
                    "Show the sleeve"
                } else {
                    "Put the record on"
                },
                UiMessage::StageToggleRecord,
            ));
    }
    let size = state.player.stream_video_quality.as_deref();
    if let Some(size) = size.filter(|_| watching && !state.player.video_sizes.is_empty()) {
        tools = tools.push(tip_at(
            size_button(
                size,
                12.0,
                FONT_BOLD,
                if state.stage.choosing {
                    SizeLook::On
                } else {
                    SizeLook::Quiet
                },
                chrome,
                there,
                UiMessage::StageToggleSizes,
            ),
            "Video quality",
            tooltip::Position::Top,
            dark,
        ));
    }
    if state.stage.has_words {
        tools = tools.push(button(
            icons::MICROPHONE_STAGE,
            22.0,
            words,
            if words {
                "Hide lyrics (L)"
            } else {
                "Show lyrics (L)"
            },
            UiMessage::StageToggleLyrics,
        ));
    }
    if state.is_music_video() {
        tools = tools.push(button(
            icons::VIDEO_CAMERA,
            22.0,
            watching,
            if watching {
                "Show the sleeve"
            } else {
                "Watch the video"
            },
            UiMessage::ToggleVideo,
        ));
    }
    tools = tools.push(button(
        if state.stage.full {
            icons::CORNERS_IN
        } else {
            icons::CORNERS_OUT
        },
        22.0,
        false,
        if state.stage.full {
            "Exit full screen (Shift+F)"
        } else {
            "Fill the screen (Shift+F)"
        },
        UiMessage::StageToggleFull,
    ));

    let buttons: Element<'a, UiMessage> = if plan.two_rows {
        column![
            container(transport).center_x(Length::Fill),
            row![about, tools].spacing(16.0).align_y(Alignment::Center),
        ]
        .spacing(12.0)
        .into()
    } else {
        row![about, transport, container(tools).align_right(Length::Fill)]
            .spacing(24.0)
            .align_y(Alignment::Center)
            .into()
    };

    let sizes = (state.stage.choosing && watching).then(|| {
        let choices = sizes(state).into_iter().map(|(name, quality, chosen)| {
            let look = if chosen {
                SizeLook::Chosen
            } else {
                SizeLook::Choice
            };
            let choose = UiMessage::SetVideoQuality(quality);
            size_button(name, 14.0, FONT_SEMIBOLD, look, chrome, there, choose)
        });
        container(row(choices).spacing(6.0))
            .align_right(Length::Fill)
            .padding(Padding::new(0.0).top(14.0).horizontal(plan.pad))
    });

    column![
        container(seek).padding([0.0, plan.pad - SEEK_TRACK_INSET]),
        sizes,
        container(buttons).padding(Padding {
            top: 10.0,
            right: plan.pad - BUTTON_REACH,
            bottom: 0.0,
            left: plan.pad - BUTTON_REACH,
        }),
    ]
    .padding([26.0, 0.0])
    .into()
}

#[derive(Clone, Copy, PartialEq)]
enum SizeLook {
    /// The size that is shown, which opens the others.
    Quiet,
    On,
    /// One of those to choose from.
    Choice,
    Chosen,
}

fn size_button<'a>(
    name: impl text::IntoFragment<'a>,
    pad: f32,
    font: Font,
    look: SizeLook,
    chrome: Palette,
    there: f32,
    message: UiMessage,
) -> Element<'a, UiMessage> {
    const HEIGHT: f32 = 34.0;
    let name = text(name)
        .size(14.0)
        .font(font)
        .wrapping(text::Wrapping::None);
    button(container(name).center_y(Length::Fill))
        .height(HEIGHT)
        .padding([0.0, pad])
        .on_press(message)
        .style(move |_, status| {
            let under = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (white, text_color) = match look {
                SizeLook::Quiet if under => (0.12, chrome.ink),
                SizeLook::Quiet => (0.0, chrome.ink2),
                SizeLook::On => (0.12, chrome.ink),
                SizeLook::Choice if under => (0.18, chrome.ink),
                SizeLook::Choice => (0.1, chrome.ink),
                SizeLook::Chosen => (1.0, Color::BLACK.scale_alpha(there)),
            };
            button::Style {
                background: Some(Color::WHITE.scale_alpha(white * there).into()),
                text_color,
                border: border::rounded(HEIGHT / 2.0),
                ..button::Style::default()
            }
        })
        .into()
}

/// The sizes that the video can be shown in, and which one is chosen.
fn sizes(state: &UiState) -> Vec<(&str, VideoQuality, bool)> {
    let all = &state.player.video_sizes;
    let wanted = state.config.quality.video;
    let picked = match wanted {
        VideoQuality::Auto | VideoQuality::Fitting => None,
        _ => wanted.pick(all, 0).map(|size| size.lines),
    };
    // Nobody picks the small ones when there is anything better
    let large = all.iter().any(|size| size.lines > 240);
    let sizes = all
        .iter()
        .filter(|size| !large || size.lines > 240)
        .filter_map(|size| {
            let quality = VideoQuality::of_lines(size.lines)?;
            Some((quality.short_label(), quality, picked == Some(size.lines)))
        });
    let either = |quality: VideoQuality| (quality.short_label(), quality, wanted == quality);
    std::iter::once(either(VideoQuality::Auto))
        .chain(sizes)
        .chain(std::iter::once(either(VideoQuality::Fitting)))
        .collect()
}

/// The name of the song where it is nowhere else, or how far it is.
fn about<'a>(state: &'a UiState, track: &'a Track, chrome: Palette) -> Element<'a, UiMessage> {
    // Little pictures in a name do not fade with it
    if state.stage.bars <= 0.0 {
        return space().into();
    }
    if state.stage_words() || state.stage_watching() {
        return row![
            clip_text(&track.title)
                .size(16.0)
                .font(FONT_SEMIBOLD)
                .color(chrome.ink),
            clip_text(format!(" by {}", track_artist_line(track)))
                .size(16.0)
                .color(chrome.ink2),
        ]
        .into();
    }
    let time = if track.is_live {
        "Live".to_owned()
    } else {
        format!(
            "{} of {}",
            clock(state.effective_position()),
            clock(state.player.duration_secs)
        )
    };
    text(time).size(16.0).color(chrome.ink2).into()
}

fn next_up<'a>(next: &'a QueueItem, watching: bool, chrome: Palette) -> Element<'a, UiMessage> {
    let name = clip_text(format!("Next is {}", next.track.title)).size(14.0);
    if watching {
        return name.color(chrome.ink2).into();
    }
    button(name)
        .padding(0.0)
        .on_press(UiMessage::StageToggleQueueDrawer)
        .style(move |_, status| button::Style {
            text_color: match status {
                button::Status::Hovered | button::Status::Pressed => chrome.ink,
                _ => chrome.ink2,
            },
            ..button::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// The queue
// ---------------------------------------------------------------------------

fn queue_drawer<'a>(state: &'a UiState, dark: Palette, plan: Plan) -> Element<'a, UiMessage> {
    let head = row![
        text("Up next")
            .size(16.0)
            .font(FONT_BOLD)
            .color(dark.ink)
            .width(Length::Fill),
        tip(
            icon_button(
                icons::X.at(18.0, dark.ink2).into(),
                36.0,
                false,
                dark,
                Some(UiMessage::StageToggleQueueDrawer),
            ),
            "Close queue",
            dark
        ),
    ]
    .align_y(Alignment::Center);
    let head = container(head).padding(Padding {
        top: 12.0,
        right: 10.0,
        bottom: 8.0,
        left: 18.0,
    });
    let drawer = container(column![head, queue_list(state, dark, 24.0)])
        .width(Length::Fixed(QUEUE_DRAWER_WIDTH.min(plan.width - 40.0)))
        .height(Length::Fill);
    let glass = Frost::new(dark, 20.0)
        .tint(Color::from_rgb8(0x14, 0x11, 0x12), 0.82)
        .blur(36.0, 1.6);
    container(opaque(frosted(glass, drawer)))
        .align_right(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 64.0,
            right: 20.0,
            bottom: 152.0,
            left: 0.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// The top bar as a widget
// ---------------------------------------------------------------------------

#[derive(Default)]
struct StageTopBarState {
    previous_click: Option<(Instant, Point)>,
}

/// Frameless Stage top bar layout mirroring `BalancedTopBar`: preserves exact
/// drag-to-move, double-click maximize, and right-click system menu behavior
/// without stealing pointer events from interactive left/right controls.
struct StageTopBar<'a, M> {
    children: [Element<'a, M>; 2],
    gap: f32,
    on_drag: Option<M>,
    on_double_click: Option<M>,
    on_right_click: Option<M>,
}

impl<'a, M> StageTopBar<'a, M> {
    fn new(
        left: Element<'a, M>,
        right: Element<'a, M>,
        gap: f32,
        on_drag: Option<M>,
        on_double_click: Option<M>,
        on_right_click: Option<M>,
    ) -> Self {
        Self {
            children: [left, right],
            gap,
            on_drag,
            on_double_click,
            on_right_click,
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for StageTopBar<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<StageTopBarState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(StageTopBarState::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let min = limits.min();
        let max_h = if max.height.is_finite() {
            max.height
        } else {
            TOP_BAR_HEIGHT
        };
        let finite_w = max.width.is_finite();
        let probe_w = if finite_w { max.width } else { 1280.0 };

        // Measure right action & window controls first so they are never clipped.
        let right_limits = layout::Limits::new(Size::ZERO, Size::new(probe_w, max_h));
        let right_node =
            self.children[1]
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &right_limits);
        let right_w = right_node.size().width;

        let left_max_w = (probe_w - right_w - self.gap).max(0.0);
        let left_limits = layout::Limits::new(Size::ZERO, Size::new(left_max_w, max_h));
        let left_node =
            self.children[0]
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &left_limits);

        let total_w = if finite_w {
            max.width.max(min.width)
        } else {
            (left_node.size().width + right_w + self.gap).max(min.width)
        };
        let intrinsic_h = left_node.size().height.max(right_node.size().height);
        let total_h = if max.height.is_finite() {
            max.height.max(min.height)
        } else {
            intrinsic_h.max(min.height)
        };

        let left_y = ((total_h - left_node.size().height) * 0.5).max(0.0);
        let right_y = ((total_h - right_node.size().height) * 0.5).max(0.0);
        let right_x = (total_w - right_w).max(0.0);

        layout::Node::with_children(
            Size::new(total_w, total_h),
            vec![
                left_node.move_to(Point::new(0.0, left_y)),
                right_node.move_to(Point::new(right_x, right_y)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, child_tree), child_layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(child_tree, child_layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        for ((child, child_tree), child_layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        if !shell.is_event_captured() {
            match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                    if cursor.is_over(layout.bounds()) =>
                {
                    if let Some(position) = cursor.position() {
                        let now = Instant::now();
                        let state = tree.state.downcast_mut::<StageTopBarState>();
                        let is_double = state.previous_click.is_some_and(|(prev_at, prev_pos)| {
                            now.saturating_duration_since(prev_at) <= DOUBLE_CLICK_MAX_INTERVAL
                                && (position.x - prev_pos.x).hypot(position.y - prev_pos.y)
                                    <= DOUBLE_CLICK_MAX_DISTANCE
                        });

                        if is_double {
                            state.previous_click = None;
                            if let Some(msg) = &self.on_double_click {
                                shell.publish(msg.clone());
                                shell.capture_event();
                            }
                        } else {
                            state.previous_click = Some((now, position));
                            if let Some(msg) = &self.on_drag {
                                shell.publish(msg.clone());
                                shell.capture_event();
                            }
                        }
                    }
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
                    if cursor.is_over(layout.bounds()) =>
                {
                    if let Some(msg) = &self.on_right_click {
                        shell.publish(msg.clone());
                        shell.capture_event();
                    }
                }
                _ => {}
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, child_tree), child_layout)| {
                child.as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for ((child, child_tree), child_layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            if child_layout.bounds().intersects(viewport) {
                child.as_widget().draw(
                    child_tree,
                    renderer,
                    theme,
                    style,
                    child_layout,
                    cursor,
                    viewport,
                );
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: Clone + 'a> From<StageTopBar<'a, M>> for Element<'a, M> {
    fn from(bar: StageTopBar<'a, M>) -> Self {
        Self::new(bar)
    }
}

fn dim_palette(p: Palette, factor: f32) -> Palette {
    let f = sanitize_unit(factor);
    Palette {
        well: p.well.scale_alpha(f),
        ground: p.ground.scale_alpha(f),
        surface: p.surface.scale_alpha(f),
        raise: p.raise.scale_alpha(f),
        raise2: p.raise2.scale_alpha(f),
        glass: p.glass.scale_alpha(f),
        border: p.border.scale_alpha(f),
        border_strong: p.border_strong.scale_alpha(f),
        ink: p.ink.scale_alpha(f),
        ink2: p.ink2.scale_alpha(f),
        ink3: p.ink3.scale_alpha(f),
        accent: p.accent.scale_alpha(f),
        accent_hover: p.accent_hover.scale_alpha(f),
        on_accent: p.on_accent.scale_alpha(f),
        danger: p.danger.scale_alpha(f),
        success: p.success.scale_alpha(f),
        ..p
    }
}

fn stage_whisper_button_style(
    p: Palette,
    active: bool,
    alpha_scale: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let s = sanitize_unit(alpha_scale);
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(999.0),
        };

        let rest_fg = if active { p.accent } else { p.ink2 };
        let hover_fg = if active { p.accent } else { p.ink };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: rest_fg,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.10 * s))),
                text_color: hover_fg,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.16 * s))),
                text_color: hover_fg,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: rest_fg.scale_alpha(0.32),
                border,
                ..button::Style::default()
            },
        }
    }
}

#[inline]
fn sanitize_dim(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        fallback
    }
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(crate) fn track_cover_url<'a>(track: &'a Track, images: &ImageCache) -> Option<&'a str> {
    if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty())
        && images.has(local)
    {
        return Some(local);
    }

    if let Some(best) = best_thumbnail(&track.thumbnails, 600)
        && images.get(best).is_some()
    {
        return Some(best);
    }

    if let Some(cached) = track
        .thumbnails
        .iter()
        .rev()
        .find(|t| !t.url.is_empty() && images.has(&t.url))
    {
        return Some(cached.url.as_str());
    }

    best_thumbnail(&track.thumbnails, 600)
        .or_else(|| track.local_cover_path.as_deref().filter(|s| !s.is_empty()))
}

pub(crate) fn track_artist_line(track: &Track) -> String {
    if !track.author.trim().is_empty() {
        return track.author.clone();
    }
    let names: Vec<&str> = track
        .artists
        .iter()
        .map(|artist| artist.text.trim())
        .collect();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::image;
    use ytmusic_audio::VideoScreen;
    use ytmusic_core::{LyricLine, Lyrics, Thumbnail, VideoSize, VideoType};

    /// Measured in Electron.
    #[test]
    fn halves_are_as_wide_as_in_electron() {
        for (window, left, right, height) in [
            ((1920.0, 1040.0), 783.8, 920.2, 838.0),
            ((1280.0, 800.0), 518.2, 608.3, 598.0),
            ((1000.0, 680.0), 404.8, 475.2, 478.0),
        ] {
            let plan = Plan::new(window.0, window.1);
            assert!((plan.left - left).abs() < 0.1, "{plan:?}");
            assert!((plan.right - right).abs() < 0.1, "{plan:?}");
            assert_eq!(plan.body.height, height);
            assert!(!plan.stacked && !plan.two_rows);
        }
        let small = Plan::new(700.0, 600.0);
        assert!(small.stacked && small.two_rows && small.left == small.right);
        assert!(Plan::new(f32::NAN, -10.0).body.height > 0.0);
    }

    #[test]
    fn sizes_are_offered_as_in_electron() {
        let mut state = UiState::default();
        state.player.video_sizes = [1080, 720, 360, 240, 144]
            .map(|lines| VideoSize {
                lines,
                label: format!("{lines}p"),
                url: String::new(),
            })
            .into();
        let offered = |state: &UiState| -> Vec<(String, bool)> {
            sizes(state)
                .into_iter()
                .map(|(name, _, chosen)| (name.to_owned(), chosen))
                .collect()
        };
        let names = |offered: Vec<(String, bool)>, chosen: bool| -> Vec<String> {
            let kept = offered.into_iter().filter(|(_, is)| !chosen || *is);
            kept.map(|(name, _)| name).collect()
        };
        let all = ["Highest", "1080p", "720p", "360p", "Automatic"];
        assert_eq!(names(offered(&state), false), all);
        assert_eq!(names(offered(&state), true), ["Highest"]);
        // One it does not come in is the next one down
        state.config.quality.video = VideoQuality::P480;
        assert_eq!(names(offered(&state), true), ["360p"]);
    }

    #[test]
    fn track_cover_url_prefers_cached_assets() {
        let mut cache = ImageCache::new();
        cache.insert(
            "https://example.invalid/small.jpg".to_owned(),
            image::Handle::from_rgba(1, 1, vec![0, 0, 0, 255]),
        );

        let track = Track {
            id: "abc".to_owned(),
            title: "Song".to_owned(),
            author: "Artist".to_owned(),
            artists: Vec::new(),
            album: None,
            channel_id: None,
            duration_seconds: 180,
            thumbnails: vec![
                Thumbnail {
                    url: "https://example.invalid/small.jpg".to_owned(),
                    width: 120,
                    height: 120,
                },
                Thumbnail {
                    url: "https://example.invalid/large.jpg".to_owned(),
                    width: 800,
                    height: 800,
                },
            ],
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        };

        assert_eq!(
            track_cover_url(&track, &cache),
            Some("https://example.invalid/small.jpg")
        );
    }

    #[test]
    fn stage_view_builds_cleanly_across_modes_and_resting_states() {
        let mut state = UiState::default();
        state.stage.open = true;
        state.stage.has_words = true;
        state.player.stream_codec = Some("opus".to_owned());
        state.player.stream_bitrate_kbps = Some(256);
        state.player.duration_secs = 214.0;
        state.player.position_secs = 42.0;
        state.player.track = Some(Track {
            id: "trk1".to_owned(),
            title: "Midnight Horizon".to_owned(),
            author: "Aurora Signal".to_owned(),
            artists: Vec::new(),
            album: None,
            channel_id: None,
            duration_seconds: 214,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Like,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        });
        state.lyrics.lyrics = Some(Lyrics {
            lines: vec![
                LyricLine {
                    start_secs: 0.0,
                    end_secs: 4.0,
                    text: "City lights dissolve into the silver rain".to_owned(),
                },
                LyricLine {
                    start_secs: 4.0,
                    end_secs: 8.0,
                    text: "Neon reflections dancing across the open bay".to_owned(),
                },
            ],
            plain: None,
            source: Some("LyricFind".to_owned()),
            borrowed: false,
            unsure: false,
        });
        state.lyrics.active_line = Some(1);

        for resting in [false, true] {
            for record in [true, false] {
                for show_lyrics in [true, false] {
                    for show_queue in [false, true] {
                        state.stage.resting = resting;
                        state.config.appearance.record = record;
                        state.stage.words = show_lyrics;
                        state.stage.queue.want(show_queue);
                        let _el = stage_view(&state);
                    }
                }
            }
        }

        // Plain lyrics & live stream states build cleanly too.
        state.lyrics.lyrics = Some(Lyrics {
            lines: Vec::new(),
            plain: Some("Line one\n\nLine two".to_owned()),
            source: Some("Source: Musixmatch".to_owned()),
            borrowed: false,
            unsure: false,
        });
        if let Some(t) = state.player.track.as_mut() {
            t.is_live = true;
        }
        state.stage.resting = false;
        state.stage.words = true;
        drop(stage_view(&state));

        if let Some(track) = state.player.track.as_mut() {
            track.video_type = VideoType::MusicVideo;
        }
        state.player.stream_video_quality = Some("1080p".to_owned());
        for (screen, choosing, full) in [
            (None, false, false),
            (Some(VideoScreen::still(4, 2, vec![128; 12])), true, false),
            (Some(VideoScreen::still(4, 2, vec![128; 12])), false, true),
        ] {
            state.video = screen;
            state.stage.choosing = choosing;
            state.stage.full = full;
            state.stage.resting = full;
            let _video = stage_view(&state);
        }
    }
}

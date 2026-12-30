//! Fullscreen immersive Stage showcase for `ytmusic-ui`.
//!
//! Renders a forced-dark experience layered over the full-bleed `FlowShader`
//! living liquid-light backdrop matching Electron's `Stage.vue` and
//! `LyricsView.vue`:
//! - Whisper-subtle, borderless `56px` top chrome (`StageTopBar` supporting
//!   frameless drag-to-move, double-click maximize, and right-click system menu)
//!   with `PLAYING FROM ...` left and `Vinyl/Sleeve`, `Video`, `Lyrics`, `Queue`,
//!   `Minimize` + frameless `— □ ×` controls right, fading cleanly when
//!   `state.stage.resting` without ever hiding or collapsing the showcase.
//! - Responsive `46fr / 54fr` split when Lyrics are visible (centered single
//!   hero when hidden), pairing a left-hand visual showcase (`RecordPlayer` with
//!   `47%` circular label + `5px` `#0c0a0a` collar, `20px`-radius elevated
//!   `Sleeve`, or `18px`-radius 16:9 live video) and crisp `26px` ExtraBold
//!   title + `16px` muted artist + quality/codec metadata underneath with
//!   right-hand synced lyrics.
//! - Stage lyrics viewport (`STAGE_LYRICS_SCROLL_ID`) with a zero-width hidden
//!   scrollbar and per-line viewport-edge smoothstep fade (`ViewportFadeLine`)
//!   matching `LyricsView.vue`'s CSS `mask-image` while guaranteeing zero
//!   horizontally sliced glyphs at top or bottom edges.
//! - Open, borderless bottom transport floating directly over the living light
//!   with a full-width `SeekBar`, left `Like` + tabular timestamp (or red `LIVE`
//!   badge), center `Shuffle / Prev / 52px white Play disc / Next / Repeat`, and
//!   right `Sound` + `Volume` with a hover-only slider knob.
//! - Optional frosted dark right-hand Queue drawer (`360px` width, rich `0.95`
//!   `#141112` velvet glass, `18px` radius, `--rim` + `--shadow-float`).

use std::time::{Duration, Instant};

use iced::advanced::widget::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::alignment::{Horizontal, Vertical};
use iced::border;
use iced::widget::{
    Column, Row, Stack, button, column, container, image, mouse_area, opaque, row, scrollable,
    slider, space, stack, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Event, Font, Length, Padding, Point,
    Rectangle, Renderer, Shadow, Size, Theme, Vector, mouse,
};
use ytmusic_audio::VideoFrame;
use ytmusic_core::{
    LikeStatus, Lyrics, QueueItem, RepeatMode, Track, VideoType, active_line_index, best_thumbnail,
    clock,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::shaders::{FlowShader, flow_widget_with_grids};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::widgets::canvas::{RecordPlayerProps, record_player};
use crate::widgets::controls::{
    SeekBarProps, dock_play_button, icon_button, seek_bar, solid_skip_next_glyph,
    solid_skip_prev_glyph,
};
use crate::widgets::media::{cover, empty_state, playing_bars};

/// Stable scrollable widget ID for Stage synced lyrics auto-scrolling.
pub const STAGE_LYRICS_SCROLL_ID: &str = "ytmusic-stage-lyrics-scroll";

const TOP_BAR_HEIGHT: f32 = 56.0;
const QUEUE_DRAWER_WIDTH: f32 = 360.0;
const SIDE_BY_SIDE_MIN_WIDTH: f32 = 900.0;
const TOP_BAR_LABEL_MIN_WIDTH: f32 = 1040.0;
const RESTING_CHROME_ALPHA: f32 = 0.08;

const DOUBLE_CLICK_MAX_INTERVAL: Duration = Duration::from_millis(360);
const DOUBLE_CLICK_MAX_DISTANCE: f32 = 6.0;

/// Vinyl platter occupies `80.8%` of `RecordPlayer`; center label is `47%` of
/// the platter (`0.808 * 0.47 ≈ 0.38` of the outer widget diameter), framed by
/// a `5px` `#0c0a0a` collar matching `RecordPlayer.vue`.
const VINYL_PLATTER_RATIO: f32 = 0.808;
const VINYL_LABEL_PLATTER_RATIO: f32 = 0.47;
const VINYL_COLLAR_PX: f32 = 5.0;

/// Computed responsive layout metrics for the Stage showcase.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StageMetrics {
    viewport_w: f32,
    stage_pad: f32,
    side_by_side: bool,
    show_top_labels: bool,
    art_size: f32,
    video_w: f32,
    video_h: f32,
    meta_max_w: f32,
    volume_slider_w: f32,
}

impl StageMetrics {
    fn compute(viewport_w: f32, viewport_h: f32, show_lyrics: bool) -> Self {
        let vw = sanitize_dim(viewport_w, 1280.0);
        let vh = sanitize_dim(viewport_h, 800.0);
        let side_by_side = show_lyrics && vw >= SIDE_BY_SIDE_MIN_WIDTH;
        let show_top_labels = vw >= TOP_BAR_LABEL_MIN_WIDTH;

        // Matches Stage.vue: `--pad: clamp(24px, 4vw, 72px)`.
        let stage_pad = (vw * 0.04).clamp(24.0, 72.0).round();

        // Reserve height for 56px top bar, open bottom transport (~116px), and vertical breathing room.
        let avail_h = (vh - 196.0).max(220.0);
        let inner_w = (vw - stage_pad * 2.0).max(280.0);
        let vmin = vw.min(vh);

        let (art_size, video_w, video_h, meta_max_w) = if side_by_side {
            let left_col_w = ((inner_w - stage_pad) * 0.46).max(240.0);
            let max_art_h = (avail_h - 118.0).max(180.0);
            let vmin_target = (vmin * 0.45).clamp(220.0, 440.0);
            let art = max_art_h
                .min(left_col_w)
                .min(vmin_target)
                .clamp(180.0, 440.0)
                .round();

            let raw_vw = (left_col_w * 0.96).clamp(280.0, 580.0);
            let max_vh = (avail_h - 118.0).max(158.0);
            let vh_fit = (raw_vw * 9.0 / 16.0).min(max_vh);
            let vw_fit = (vh_fit * 16.0 / 9.0).min(left_col_w);
            let vh_final = (vw_fit * 9.0 / 16.0).round();

            (
                art,
                vw_fit.round(),
                vh_final,
                left_col_w.clamp(260.0, 540.0),
            )
        } else if show_lyrics {
            // Narrow window with lyrics stacked beneath compact artwork so lyrics never collapses.
            let max_art_h = (avail_h * 0.34 - 44.0).max(116.0);
            let art = max_art_h.min(inner_w * 0.56).clamp(116.0, 210.0).round();

            let max_vh = (avail_h * 0.32).clamp(110.0, 220.0);
            let vw_fit = (max_vh * 16.0 / 9.0).min(inner_w);
            let vh_final = (vw_fit * 9.0 / 16.0).round();

            (art, vw_fit.round(), vh_final, inner_w.clamp(240.0, 560.0))
        } else {
            // Centered single-column hero showcase with lyrics hidden.
            let max_art_h = (avail_h - 122.0).max(200.0);
            let vmin_target = (vmin * 0.48).clamp(240.0, 440.0);
            let art = max_art_h
                .min(inner_w)
                .min(vmin_target)
                .clamp(200.0, 440.0)
                .round();

            let max_vh = (avail_h - 122.0).max(180.0);
            let raw_vw = inner_w.clamp(300.0, 820.0);
            let vh_fit = (raw_vw * 9.0 / 16.0).min(max_vh);
            let vw_fit = (vh_fit * 16.0 / 9.0).min(inner_w);
            let vh_final = (vw_fit * 9.0 / 16.0).round();

            (art, vw_fit.round(), vh_final, inner_w.clamp(280.0, 660.0))
        };

        let volume_slider_w = if vw >= 920.0 {
            108.0
        } else if vw >= 720.0 {
            82.0
        } else {
            64.0
        };

        Self {
            viewport_w: vw,
            stage_pad,
            side_by_side,
            show_top_labels,
            art_size,
            video_w,
            video_h,
            meta_max_w,
            volume_slider_w,
        }
    }
}

/// Renders the fullscreen immersive Stage experience.
///
/// Always uses a forced-dark palette derived from `state.track_seed` so Light
/// Mode settings can never reduce contrast over the living liquid-light shader.
pub fn stage_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let dark = Palette::forced_dark(state.track_seed);
    let metrics =
        StageMetrics::compute(state.viewport_w, state.viewport_h, state.stage.show_lyrics);

    // Layer 0: Full-bleed living liquid-light WGSL backdrop sampling the blurred sleeve grid.
    let backdrop = flow_widget_with_grids(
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

    // Layer 1: Borderless top chrome + center 46fr/54fr showcase + open bottom transport.
    let foreground_layout = column![
        top_bar(state, dark, metrics),
        center_stage(state, dark, metrics),
        bottom_transport(state, dark, metrics),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let foreground = mouse_area(
        container(foreground_layout)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_move(|_| UiMessage::StagePointerActivity);

    let mut layers: Stack<'a, UiMessage> = stack![backdrop, foreground];

    // Layer 2: Optional frosted dark right-hand Queue drawer (`360px`, `#141112 @ 0.95`).
    if state.stage.show_queue_drawer {
        layers = layers.push(queue_drawer(state, dark, metrics));
    }

    layers.width(Length::Fill).height(Length::Fill).into()
}

// ---------------------------------------------------------------------------
// Top Bar (56px, borderless whisper controls + drag/double-click maximize)
// ---------------------------------------------------------------------------

fn top_bar<'a>(state: &'a UiState, dark: Palette, metrics: StageMetrics) -> Element<'a, UiMessage> {
    let resting = state.stage.resting;
    let chrome = chrome_palette(dark, resting);
    let alpha_scale = if resting { RESTING_CHROME_ALPHA } else { 1.0 };

    let source_caption = container(build_source_caption(state, chrome))
        .align_y(Vertical::Center)
        .clip(true);

    let video_active = state.stage.show_video;
    let vinyl_active = state.stage.vinyl_mode;
    let lyrics_active = state.stage.show_lyrics;
    let queue_active = state.stage.show_queue_drawer;

    let vinyl_label = if vinyl_active { "Vinyl" } else { "Sleeve" };
    let vinyl_btn = stage_top_toggle(
        icons::disc(
            16.0,
            if vinyl_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        vinyl_label,
        metrics.show_top_labels,
        vinyl_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleVinyl,
    );

    let video_btn = stage_top_toggle(
        icons::video(
            16.0,
            if video_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        "Video",
        metrics.show_top_labels,
        video_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleVideo,
    );

    let lyrics_btn = stage_top_toggle(
        icons::lyrics(
            16.0,
            if lyrics_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        "Lyrics",
        metrics.show_top_labels,
        lyrics_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleLyrics,
    );

    let queue_btn = stage_top_toggle(
        icons::list_music(
            16.0,
            if queue_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        "Queue",
        metrics.show_top_labels,
        queue_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleQueueDrawer,
    );

    let exit_btn = stage_borderless_icon_button(
        icons::minimize(17.0, chrome.ink2).into(),
        38.0,
        false,
        chrome,
        alpha_scale,
        Some(UiMessage::OpenStage(false)),
    );

    let win_divider = container(space())
        .width(Length::Fixed(1.0))
        .height(Length::Fixed(16.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                0.14 * alpha_scale,
            ))),
            ..container::Style::default()
        });

    let win_min_btn = stage_borderless_icon_button(
        icons::minus(15.0, chrome.ink2).into(),
        34.0,
        false,
        chrome,
        alpha_scale,
        Some(UiMessage::WindowMinimize),
    );
    let win_max_icon: Element<'a, UiMessage> = if state.window_maximized {
        icons::copy(13.0, chrome.ink2).into()
    } else {
        icons::window_maximize(13.0, chrome.ink2).into()
    };
    let win_max_btn = stage_borderless_icon_button(
        win_max_icon,
        34.0,
        false,
        chrome,
        alpha_scale,
        Some(UiMessage::WindowToggleMaximize),
    );
    let win_close_btn = stage_window_close_button(chrome, alpha_scale);

    let right_controls = row![
        vinyl_btn,
        video_btn,
        lyrics_btn,
        queue_btn,
        exit_btn,
        container(win_divider).padding([0.0, 4.0]),
        win_min_btn,
        win_max_btn,
        win_close_btn,
    ]
    .spacing(4.0)
    .align_y(Alignment::Center);

    let bar_inner = StageTopBar::new(
        source_caption.into(),
        right_controls.into(),
        16.0,
        Some(UiMessage::WindowDrag),
        Some(UiMessage::WindowToggleMaximize),
        Some(UiMessage::WindowShowSystemMenu),
    );

    let pad_x = if metrics.viewport_w >= 1100.0 {
        24.0
    } else {
        16.0
    };

    container(bar_inner)
        .width(Length::Fill)
        .height(Length::Fixed(TOP_BAR_HEIGHT))
        .padding([0.0, pad_x])
        .into()
}

fn stage_window_close_button<'a>(chrome: Palette, alpha_scale: f32) -> Element<'a, UiMessage> {
    let s = sanitize_unit(alpha_scale);
    button(container(icons::close(15.0, chrome.ink2)).center(Length::Fill))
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

fn build_source_caption<'a>(state: &'a UiState, chrome: Palette) -> Element<'a, UiMessage> {
    let Some(track) = state.player.track.as_ref() else {
        return column![
            text("STAGE")
                .size(10.0)
                .font(FONT_SEMIBOLD)
                .color(chrome.ink3),
            text("Nothing playing")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(chrome.ink2),
        ]
        .spacing(1.0)
        .into();
    };

    let eyebrow = if state.player.is_local {
        "PLAYING FROM DOWNLOADS"
    } else if track
        .album
        .as_ref()
        .is_some_and(|a| !a.text.trim().is_empty())
    {
        "PLAYING FROM ALBUM"
    } else {
        match track.video_type {
            VideoType::MusicVideo => "MUSIC VIDEO",
            VideoType::PodcastEpisode => "PODCAST EPISODE",
            VideoType::MusicUploaded => "UPLOADED TRACK",
            VideoType::MusicAudio | VideoType::Unknown => "NOW PLAYING",
        }
    };

    let caption_label: Element<'a, UiMessage> =
        if let Some(album) = track.album.as_ref().filter(|a| !a.text.trim().is_empty()) {
            let album_text = text(album.text.as_str())
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .color(chrome.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None);

            if let Some(browse) = album.browse.clone() {
                button(album_text)
                    .padding([1.0, 2.0])
                    .style(inline_link_button_style(chrome.ink, chrome.accent_hover))
                    .on_press(UiMessage::OpenBrowse(browse))
                    .into()
            } else {
                album_text.into()
            }
        } else if !track.author.trim().is_empty() {
            text(track.author.as_str())
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(chrome.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None)
                .into()
        } else {
            text("Stage")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(chrome.ink2)
                .into()
        };

    column![
        text(eyebrow)
            .size(10.0)
            .font(FONT_SEMIBOLD)
            .color(chrome.ink3),
        caption_label,
    ]
    .spacing(1.0)
    .into()
}

#[allow(clippy::too_many_arguments)]
fn stage_top_toggle<'a>(
    icon: Element<'a, UiMessage>,
    label: &'static str,
    show_label: bool,
    active: bool,
    chrome: Palette,
    alpha_scale: f32,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    if show_label {
        let label_color = if active { chrome.accent } else { chrome.ink2 };
        let content = row![
            icon,
            text(label)
                .size(13.0)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .color(label_color)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center);

        button(content)
            .height(Length::Fixed(36.0))
            .padding([0.0, 12.0])
            .on_press(on_press)
            .style(stage_whisper_button_style(chrome, active, alpha_scale))
            .into()
    } else {
        stage_borderless_icon_button(icon, 38.0, active, chrome, alpha_scale, Some(on_press))
    }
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
// Center Stage Showcase (46fr / 54fr split; NEVER hidden or dimmed on resting)
// ---------------------------------------------------------------------------

fn center_stage<'a>(
    state: &'a UiState,
    dark: Palette,
    metrics: StageMetrics,
) -> Element<'a, UiMessage> {
    let showcase = visual_showcase(state, dark, metrics);

    if state.stage.show_lyrics {
        let lyrics_panel = lyrics_showcase(state, dark, metrics.side_by_side);

        if metrics.side_by_side {
            let left_col = container(showcase)
                .width(Length::FillPortion(46))
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center);

            let right_col = container(lyrics_panel)
                .width(Length::FillPortion(54))
                .height(Length::Fill);

            container(
                row![left_col, right_col]
                    .spacing(metrics.stage_pad)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 4.0,
                right: metrics.stage_pad,
                bottom: 4.0,
                left: metrics.stage_pad,
            })
            .into()
        } else {
            // Narrow window with lyrics: compact visual header on top, full remaining
            // vertical Fill allocated to lyrics so lyrics never collapses to 0px.
            let top_visual = container(showcase)
                .width(Length::Fill)
                .height(Length::Shrink)
                .align_x(Horizontal::Center)
                .padding(Padding {
                    top: 4.0,
                    right: 20.0,
                    bottom: 8.0,
                    left: 20.0,
                });

            let bottom_lyrics = container(lyrics_panel)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding {
                    top: 4.0,
                    right: 20.0,
                    bottom: 4.0,
                    left: 20.0,
                });

            column![top_visual, bottom_lyrics]
                .spacing(12.0)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }
    } else {
        container(showcase)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .padding(Padding {
                top: 8.0,
                right: metrics.stage_pad,
                bottom: 8.0,
                left: metrics.stage_pad,
            })
            .into()
    }
}

fn visual_showcase<'a>(
    state: &'a UiState,
    dark: Palette,
    metrics: StageMetrics,
) -> Element<'a, UiMessage> {
    let thumb_url = state
        .player
        .track
        .as_ref()
        .and_then(|t| track_cover_url(t, &state.images));

    let media_visual: Element<'a, UiMessage> = if state.stage.show_video
        && let Some(frame) = state
            .video_frame
            .as_ref()
            .filter(|f| is_valid_video_frame(f))
    {
        live_video_canvas(frame, metrics.video_w, metrics.video_h)
    } else if state.stage.vinyl_mode {
        vinyl_showcase(state, thumb_url, metrics.art_size, dark)
    } else {
        sleeve_showcase(thumb_url, metrics.art_size, &state.images, dark)
    };

    let metadata = track_metadata_block(state, dark, metrics.meta_max_w);
    let compact = !metrics.side_by_side && state.stage.show_lyrics;

    column![media_visual, metadata]
        .spacing(if compact { 12.0 } else { 20.0 })
        .align_x(Alignment::Center)
        .width(Length::Shrink)
        .into()
}

fn live_video_canvas<'a>(frame: &'a VideoFrame, width: f32, height: f32) -> Element<'a, UiMessage> {
    let handle = image::Handle::from_rgba(frame.width, frame.height, frame.rgba.as_ref().to_vec());
    let video_img = image(handle)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .content_fit(ContentFit::Cover)
        .border_radius(border::radius(18.0));

    container(video_img)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::BLACK)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(18.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.56),
                offset: Vector::new(0.0, 24.0),
                blur_radius: 56.0,
            },
            ..container::Style::default()
        })
        .into()
}

fn vinyl_showcase<'a>(
    state: &'a UiState,
    thumb_url: Option<&str>,
    art_size: f32,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let disc = record_player(RecordPlayerProps {
        spectrum: state.spectrum,
        playing: state.is_playing(),
        angle_rad: state.stage.vinyl_angle_rad,
        palette: dark,
        size: art_size,
    });

    // 47%-diameter circular label relative to the 80.8% vinyl platter, framed by a 5px `#0c0a0a` collar.
    let center_art_size = (art_size * VINYL_PLATTER_RATIO * VINYL_LABEL_PLATTER_RATIO)
        .round()
        .max(48.0);
    let ring_outer_size = center_art_size + VINYL_COLLAR_PX * 2.0;
    let collar_color = Color::from_rgb(12.0 / 255.0, 10.0 / 255.0, 10.0 / 255.0);

    let center_cover = cover(
        thumb_url,
        center_art_size,
        center_art_size * 0.5,
        true,
        &state.images,
        dark,
    );

    let framed_label = container(center_cover)
        .width(Length::Fixed(ring_outer_size))
        .height(Length::Fixed(ring_outer_size))
        .padding(VINYL_COLLAR_PX)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(collar_color)),
            border: Border {
                color: collar_color,
                width: VINYL_COLLAR_PX,
                radius: border::radius(ring_outer_size * 0.5),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
            ..container::Style::default()
        });

    let centered_cover = container(framed_label)
        .width(Length::Fixed(art_size))
        .height(Length::Fixed(art_size))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center);

    // Tactile center spindle pin resting above the circular label.
    let pin_size = (art_size * VINYL_PLATTER_RATIO * 0.022)
        .clamp(7.0, 10.0)
        .round();
    let spindle_pin = container(
        container(space())
            .width(Length::Fixed(pin_size))
            .height(Length::Fixed(pin_size))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgb(
                    10.0 / 255.0,
                    9.0 / 255.0,
                    9.0 / 255.0,
                ))),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.22),
                    width: 1.5,
                    radius: border::radius(pin_size * 0.5),
                },
                ..container::Style::default()
            }),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(art_size))
    .align_x(Horizontal::Center)
    .align_y(Vertical::Center);

    stack![disc, centered_cover, spindle_pin]
        .width(Length::Fixed(art_size))
        .height(Length::Fixed(art_size))
        .into()
}

fn sleeve_showcase<'a>(
    thumb_url: Option<&str>,
    art_size: f32,
    images: &'a ImageCache,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let sleeve_size = (art_size * 0.88).round().max(96.0);
    let art = cover(thumb_url, sleeve_size, 20.0, false, images, dark);

    container(art)
        .width(Length::Fixed(sleeve_size))
        .height(Length::Fixed(sleeve_size))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                width: 1.0,
                radius: border::radius(20.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.56),
                offset: Vector::new(0.0, 34.0),
                blur_radius: 88.0,
            },
            ..container::Style::default()
        })
        .into()
}

fn track_metadata_block<'a>(
    state: &'a UiState,
    dark: Palette,
    max_width: f32,
) -> Element<'a, UiMessage> {
    let Some(track) = state.player.track.as_ref() else {
        return column![
            text("Ready to listen")
                .size(26.0)
                .font(FONT_EXTRABOLD)
                .color(Color::WHITE),
            text("Pick a track to launch Stage visuals and live lyrics.")
                .size(14.5)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.74))
                .align_x(Horizontal::Center),
        ]
        .spacing(6.0)
        .align_x(Alignment::Center)
        .max_width(max_width)
        .into();
    };

    let title_size = stage_title_size(track.title.as_str(), 26.0, 20.0);
    let title_el = container(
        text(track.title.as_str())
            .size(title_size)
            .font(FONT_EXTRABOLD)
            .line_height(1.08_f32)
            .color(Color::WHITE)
            .align_x(Horizontal::Center)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .max_width(max_width)
    .align_x(Horizontal::Center);

    let artists_el = build_artist_links(track, max_width);
    let metadata_el = build_quality_metadata(state, track, dark);

    let mut meta_col = column![title_el, artists_el]
        .spacing(5.0)
        .align_x(Alignment::Center)
        .max_width(max_width);

    if let Some(meta_line) = metadata_el {
        meta_col = meta_col.push(container(meta_line).padding(Padding {
            top: 2.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    meta_col.into()
}

fn stage_title_size(title: &str, max_size: f32, min_size: f32) -> f32 {
    let chars = title.trim().chars().count();
    if chars <= 28 {
        return max_size;
    }
    let t = ((chars - 28) as f32 / 56.0).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powf(1.3);
    let raw = max_size - (max_size - min_size) * eased;
    ((raw * 2.0).round() * 0.5).clamp(min_size, max_size)
}

fn build_artist_links<'a>(track: &'a Track, max_width: f32) -> Element<'a, UiMessage> {
    let artist_muted = Color::from_rgba(1.0, 1.0, 1.0, 0.74);
    let sep_muted = Color::from_rgba(1.0, 1.0, 1.0, 0.44);

    if !track.artists.is_empty() {
        let mut artist_row: Row<'a, UiMessage> = Row::new().spacing(2.0).align_y(Alignment::Center);

        let mut shown = 0usize;
        for artist in &track.artists {
            let name = artist.text.trim();
            if name.is_empty() {
                continue;
            }
            if shown > 0 {
                artist_row = artist_row.push(text("·").size(15.5).color(sep_muted));
            }

            if let Some(browse) = artist.browse.clone() {
                let link_btn = button(
                    text(name)
                        .size(16.0)
                        .font(FONT_MEDIUM)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                )
                .padding([2.0, 5.0])
                .style(inline_link_button_style(artist_muted, Color::WHITE))
                .on_press(UiMessage::OpenBrowse(browse));
                artist_row = artist_row.push(link_btn);
            } else {
                artist_row = artist_row.push(
                    container(
                        text(name)
                            .size(16.0)
                            .font(FONT_MEDIUM)
                            .color(artist_muted)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    )
                    .padding([2.0, 4.0]),
                );
            }
            shown += 1;
        }

        if shown > 0 {
            return container(
                artist_row
                    .wrap()
                    .vertical_spacing(4.0)
                    .align_x(Horizontal::Center),
            )
            .max_width(max_width)
            .align_x(Horizontal::Center)
            .into();
        }
    }

    let fallback = if track.author.trim().is_empty() {
        "Unknown artist"
    } else {
        track.author.as_str()
    };

    container(
        text(fallback)
            .size(16.0)
            .font(FONT_MEDIUM)
            .color(artist_muted)
            .align_x(Horizontal::Center)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .max_width(max_width)
    .align_x(Horizontal::Center)
    .into()
}

fn build_quality_metadata<'a>(
    state: &'a UiState,
    track: &'a Track,
    dark: Palette,
) -> Option<Element<'a, UiMessage>> {
    let mut parts: Vec<(String, Color)> = Vec::new();
    let muted = Color::from_rgba(1.0, 1.0, 1.0, 0.50);

    if track.is_live {
        parts.push(("LIVE".to_owned(), dark.danger));
    }

    if state.player.is_local {
        parts.push(("Offline".to_owned(), muted));
    } else if state.is_track_downloaded(&track.id) {
        parts.push(("Downloaded".to_owned(), muted));
    }

    if let Some(quality_label) = format_quality_badge(
        state.player.stream_codec.as_deref(),
        state.player.stream_bitrate_kbps,
    ) {
        parts.push((quality_label, muted));
    }

    if state.stage.show_video
        && let Some(vq) = state
            .player
            .stream_video_quality
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        parts.push((vq.to_owned(), muted));
    }

    if state.sound.loop_a.is_some() || state.sound.loop_b.is_some() {
        parts.push(("A–B Loop".to_owned(), dark.accent.scale_alpha(0.88)));
    }

    if (state.config.sound.speed - 1.0).abs() > 0.01 {
        parts.push((
            format!("{:.2}×", state.config.sound.speed),
            dark.accent.scale_alpha(0.88),
        ));
    }

    if parts.is_empty() {
        return None;
    }

    let sep_color = Color::from_rgba(1.0, 1.0, 1.0, 0.30);
    let mut meta_row: Row<'a, UiMessage> = Row::with_capacity(parts.len() * 2)
        .spacing(6.0)
        .align_y(Alignment::Center);

    for (idx, (label, color)) in parts.into_iter().enumerate() {
        if idx > 0 {
            meta_row = meta_row.push(text("·").size(12.5).color(sep_color));
        }
        meta_row = meta_row.push(
            text(label)
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(color)
                .wrapping(text::Wrapping::None),
        );
    }

    Some(
        meta_row
            .wrap()
            .vertical_spacing(4.0)
            .align_x(Horizontal::Center)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Stage Synced Lyrics Showcase (hidden scrollbar + soft masked viewport fade)
// ---------------------------------------------------------------------------

fn lyrics_showcase<'a>(
    state: &'a UiState,
    dark: Palette,
    side_by_side: bool,
) -> Element<'a, UiMessage> {
    let inner_pad = if side_by_side {
        Padding {
            top: 12.0,
            right: 8.0,
            bottom: 12.0,
            left: 12.0,
        }
    } else {
        Padding {
            top: 4.0,
            right: 8.0,
            bottom: 4.0,
            left: 8.0,
        }
    };

    // Full-height Fill chain guarantees synced lyrics never collapses to 0px.
    container(stage_lyrics_view(state, dark))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(inner_pad)
        .into()
}

fn stage_lyrics_view<'a>(state: &'a UiState, dark: Palette) -> Element<'a, UiMessage> {
    if state.player.track.is_none() {
        return empty_state(
            icons::lyrics(28.0, dark.ink3),
            "Nothing playing yet",
            "Start playing a song to follow along with its lyrics.",
            None,
            dark,
        );
    }

    if state.lyrics.loading {
        return stage_lyrics_loading_skeleton(dark);
    }

    let Some(lyrics) = state.lyrics.lyrics.as_ref() else {
        return empty_state(
            icons::lyrics(28.0, dark.ink3),
            "No lyrics available for this track",
            "Lyrics weren't provided for this recording.",
            None,
            dark,
        );
    };

    let has_synced = !lyrics.lines.is_empty();
    let plain_text = lyrics
        .plain
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if !has_synced && plain_text.is_none() {
        return empty_state(
            icons::lyrics(28.0, dark.ink3),
            "No lyrics available for this track",
            "Lyrics weren't provided for this recording.",
            None,
            dark,
        );
    }

    let active_idx = if has_synced {
        state.lyrics.active_line.or_else(|| {
            active_line_index(
                &lyrics.lines,
                state.effective_position(),
                state.lyrics.offset_secs,
            )
        })
    } else {
        None
    };

    let mut root = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(0.0);

    // Non-scrolled contextual banners pinned cleanly above the lyrics viewport.
    let mut top_banners = Column::new()
        .width(Length::Fill)
        .spacing(8.0)
        .padding(Padding {
            top: 4.0,
            right: 16.0,
            bottom: 8.0,
            left: 16.0,
        });
    let mut has_banner = false;

    if has_synced && state.lyrics.lining_up {
        has_banner = true;
        top_banners = top_banners.push(stage_line_up_banner(dark));
    } else if state.lyrics.card_picker_open {
        has_banner = true;
        top_banners = top_banners.push(stage_card_picker_banner(
            state.lyrics.card_selected_lines.len(),
            state.lyrics.card_exporting,
            dark,
        ));
    }

    if let Some(caption) = lyrics_status_caption(lyrics, state.lyrics.offset_secs) {
        has_banner = true;
        top_banners = top_banners.push(stage_lyrics_info_caption(caption, dark));
    }

    if has_synced
        && state.lyrics.manual_scroll
        && active_idx.is_some()
        && !state.lyrics.lining_up
        && !state.lyrics.card_picker_open
    {
        has_banner = true;
        top_banners = top_banners.push(stage_return_to_active_pill(dark));
    }

    if has_banner {
        root = root.push(top_banners);
    }

    let scroll_body: Element<'a, UiMessage> = if has_synced {
        stage_synced_lyrics_list(state, lyrics, active_idx, dark)
    } else if let Some(plain) = plain_text {
        stage_plain_lyrics_list(state, lyrics, plain, dark)
    } else {
        space().into()
    };

    // Zero-width hidden scrollbar + `clip(true)` wrapper so `ViewportFadeLine`
    // always receives the exact lyrics viewport rectangle even on short lyrics.
    let viewport = container(
        scrollable(scroll_body)
            .id(STAGE_LYRICS_SCROLL_ID)
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::hidden(),
            ))
            .style(hidden_scrollable_style())
            .on_scroll(|vp| UiMessage::LyricsScrolled(vp.absolute_offset().y)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true);

    root.push(viewport).into()
}

fn stage_synced_lyrics_list<'a>(
    state: &'a UiState,
    lyrics: &'a Lyrics,
    active_idx: Option<usize>,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let font_size = 28.0_f32;
    let line_spacing = 20.0_f32;
    let pad_x = 16.0_f32;
    let pad_top = 64.0_f32;
    let pad_bottom = 360.0_f32;
    let btn_pad = [2.0, 4.0];

    let inactive_color = Color::from_rgba(1.0, 1.0, 1.0, 0.34);
    let unsure_color = Color::from_rgba(1.0, 1.0, 1.0, 0.86);

    let mut lines_col = Column::with_capacity(lyrics.lines.len() + 1)
        .width(Length::Fill)
        .spacing(line_spacing)
        .padding(Padding {
            top: pad_top,
            right: pad_x,
            bottom: pad_bottom,
            left: pad_x,
        });

    let card_picker = state.lyrics.card_picker_open;
    let needs_line_up = lyrics.unsure && state.lyrics.offset_secs.abs() < 0.005;
    let lining_up = state.lyrics.lining_up || needs_line_up;

    for (idx, line) in lyrics.lines.iter().enumerate() {
        let is_active = !needs_line_up && active_idx == Some(idx);
        let is_selected = card_picker && state.lyrics.card_selected_lines.contains(&idx);
        let display_text = if line.text.trim().is_empty() {
            "♪"
        } else {
            line.text.as_str()
        };

        let on_click = if card_picker {
            UiMessage::LyricsToggleCardLine(idx)
        } else if lining_up {
            UiMessage::LyricsLineUpAt(idx)
        } else {
            UiMessage::LyricsSeekToLine(idx)
        };

        let base_color = if card_picker {
            if is_selected {
                Color::WHITE
            } else {
                inactive_color
            }
        } else if needs_line_up {
            unsure_color
        } else if is_active {
            Color::WHITE
        } else {
            inactive_color
        };

        // Color-only active transition: identical font size, weight, line height,
        // and padding across every line so text never jumps or bounces.
        let raw_line = text(display_text)
            .size(font_size)
            .font(FONT_EXTRABOLD)
            .line_height(1.26_f32)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill);

        let faded_line: Element<'a, UiMessage> =
            ViewportFadeLine::new(raw_line, is_active && !card_picker, None).into();

        let line_btn = button(faded_line)
            .width(Length::Fill)
            .padding(btn_pad)
            .style(stage_lyric_line_button_style(
                dark,
                base_color,
                is_active && !card_picker,
                is_selected,
                needs_line_up && !card_picker,
            ))
            .on_press(on_click);

        lines_col = lines_col.push(line_btn);
    }

    if let Some(attribution) = format_lyrics_source(lyrics.source.as_deref()) {
        let source_text = text(attribution)
            .size(13.0)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph);
        let faded_source: Element<'a, UiMessage> =
            ViewportFadeLine::new(source_text, false, Some(dark.ink3)).into();
        lines_col = lines_col.push(container(faded_source).padding(Padding {
            top: 22.0,
            right: 4.0,
            bottom: 0.0,
            left: 4.0,
        }));
    }

    lines_col.into()
}

fn stage_plain_lyrics_list<'a>(
    state: &'a UiState,
    lyrics: &'a Lyrics,
    plain: &'a str,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let font_size = 22.0_f32;
    let pad_x = 16.0_f32;
    let pad_top = 48.0_f32;
    let pad_bottom = 180.0_f32;

    let mut col = Column::new()
        .width(Length::Fill)
        .spacing(10.0)
        .padding(Padding {
            top: pad_top,
            right: pad_x,
            bottom: pad_bottom,
            left: pad_x,
        });

    let card_picker = state.lyrics.card_picker_open;
    let unselected_color = Color::from_rgba(1.0, 1.0, 1.0, 0.55);

    for (idx, raw_line) in plain.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            col = col.push(space().height(Length::Fixed(12.0)));
            continue;
        }

        if card_picker {
            let is_selected = state.lyrics.card_selected_lines.contains(&idx);
            let base_color = if is_selected {
                Color::WHITE
            } else {
                unselected_color
            };
            let raw_text = text(trimmed)
                .size(font_size)
                .font(FONT_MEDIUM)
                .line_height(1.55_f32)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill);
            let faded: Element<'a, UiMessage> =
                ViewportFadeLine::new(raw_text, is_selected, None).into();
            let line_btn = button(faded)
                .width(Length::Fill)
                .padding([3.0, 6.0])
                .style(stage_lyric_line_button_style(
                    dark,
                    base_color,
                    false,
                    is_selected,
                    false,
                ))
                .on_press(UiMessage::LyricsToggleCardLine(idx));
            col = col.push(line_btn);
        } else {
            let raw_text = text(trimmed)
                .size(font_size)
                .font(FONT_MEDIUM)
                .line_height(1.55_f32)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill);
            let faded: Element<'a, UiMessage> =
                ViewportFadeLine::new(raw_text, false, Some(Color::WHITE)).into();
            col = col.push(faded);
        }
    }

    if let Some(attribution) = format_lyrics_source(lyrics.source.as_deref()) {
        let source_text = text(attribution)
            .size(13.0)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph);
        let faded_source: Element<'a, UiMessage> =
            ViewportFadeLine::new(source_text, false, Some(dark.ink3)).into();
        col = col.push(container(faded_source).padding(Padding {
            top: 22.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    col.into()
}

fn stage_line_up_banner<'a>(dark: Palette) -> Element<'a, UiMessage> {
    let banner_row = row![
        icons::lyrics(14.0, dark.accent),
        text("Tap the line you hear right now")
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(dark.ink)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
        icon_button(
            icons::close(13.0, dark.ink2).into(),
            28.0,
            false,
            dark,
            Some(UiMessage::LyricsToggleLineUp),
        ),
    ]
    .spacing(8.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(banner_row)
        .width(Length::Fill)
        .padding([10.0, 14.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.12))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(14.0),
            },
            ..container::Style::default()
        })
        .into()
}

fn stage_card_picker_banner<'a>(
    selected_count: usize,
    exporting: bool,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let prompt_label = if selected_count == 0 {
        "Select lines for your lyric card".to_owned()
    } else if selected_count == 1 {
        "1 line selected".to_owned()
    } else {
        format!("{selected_count} lines selected")
    };

    let export_label = if exporting { "Saving…" } else { "Save PNG" };
    let can_export = selected_count > 0 && !exporting;

    let export_btn = button(
        text(export_label)
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None),
    )
    .padding([5.0, 12.0])
    .style(theme::accent_button_style(dark))
    .on_press_maybe(can_export.then_some(UiMessage::LyricsExportCardPng));

    let cancel_btn = icon_button(
        icons::close(13.0, dark.ink2).into(),
        28.0,
        false,
        dark,
        Some(UiMessage::LyricsToggleCardPicker),
    );

    container(
        row![
            text(prompt_label)
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .color(dark.ink)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
            export_btn,
            cancel_btn,
        ]
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([10.0, 14.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.12))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(14.0),
        },
        ..container::Style::default()
    })
    .into()
}

fn stage_lyrics_info_caption<'a>(caption: &'static str, dark: Palette) -> Element<'a, UiMessage> {
    container(
        row![
            icons::info(13.0, dark.ink3),
            text(caption)
                .size(12.5)
                .color(dark.ink2)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        ]
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([9.0, 14.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(12.0),
        },
        ..container::Style::default()
    })
    .into()
}

fn stage_return_to_active_pill<'a>(dark: Palette) -> Element<'a, UiMessage> {
    container(
        button(
            row![
                icons::lyrics(12.5, dark.ink),
                text("Return to active line")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .height(Length::Fill),
        )
        .height(Length::Fixed(34.0))
        .padding([0.0, 14.0])
        .style(move |_theme: &Theme, status| {
            let alpha = match status {
                button::Status::Hovered => 0.92,
                button::Status::Pressed => 0.98,
                button::Status::Disabled => 0.50,
                button::Status::Active => 0.82,
            };
            button::Style {
                background: Some(Background::Color(dark.raise.scale_alpha(alpha))),
                text_color: dark.ink,
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                    width: 1.0,
                    radius: border::radius(17.0),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.34),
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 14.0,
                },
                ..button::Style::default()
            }
        })
        .on_press(UiMessage::LyricsReturnToActive),
    )
    .width(Length::Fill)
    .align_x(Horizontal::Center)
    .into()
}

fn stage_lyrics_loading_skeleton<'a>(dark: Palette) -> Element<'a, UiMessage> {
    const LINE_PORTIONS: [u16; 8] = [76, 58, 86, 48, 72, 82, 54, 66];

    let mut col = Column::with_capacity(LINE_PORTIONS.len())
        .width(Length::Fill)
        .spacing(22.0)
        .padding(Padding {
            top: 56.0,
            right: 16.0,
            bottom: 40.0,
            left: 16.0,
        });

    for (i, &portion) in LINE_PORTIONS.iter().enumerate() {
        let fill = if i == 2 {
            dark.ink.scale_alpha(0.16)
        } else {
            dark.ink.scale_alpha(0.08)
        };
        let bar = container(space())
            .width(Length::FillPortion(portion))
            .height(Length::Fixed(26.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(8.0),
                },
                ..container::Style::default()
            });

        let row_line =
            row![bar, space().width(Length::FillPortion(100 - portion))].width(Length::Fill);

        col = col.push(row_line);
    }

    container(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn lyrics_status_caption(lyrics: &Lyrics, offset_secs: f64) -> Option<&'static str> {
    if lyrics.unsure && offset_secs.abs() < 0.005 {
        Some(
            "The video isn't timed like the studio song. Click the line you hear and the rest will follow.",
        )
    } else if lyrics.borrowed {
        if lyrics
            .source
            .as_deref()
            .is_some_and(|s| s.contains("SponsorBlock"))
        {
            Some("Synced from studio version · aligned by SponsorBlock")
        } else {
            Some("Synced from studio version")
        }
    } else {
        None
    }
}

fn format_lyrics_source(source: Option<&str>) -> Option<String> {
    let trimmed = source?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("source") || lower.starts_with("lyrics") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("Source: {trimmed}"))
    }
}

fn stage_lyric_line_button_style(
    dark: Palette,
    base_color: Color,
    is_active: bool,
    selected: bool,
    accent_hover: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_color = if accent_hover {
        dark.accent
    } else if is_active {
        Color::WHITE
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.72)
    };
    let selected_bg = dark.accent.scale_alpha(0.18);
    let selected_hover_bg = dark.accent.scale_alpha(0.24);

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(10.0),
        };

        if selected {
            let bg = match status {
                button::Status::Hovered | button::Status::Pressed => selected_hover_bg,
                _ => selected_bg,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color::WHITE,
                border,
                ..button::Style::default()
            }
        } else {
            let text_color = match status {
                button::Status::Hovered => hover_color,
                button::Status::Pressed => Color::WHITE,
                _ => base_color,
            };
            button::Style {
                background: None,
                text_color,
                border,
                ..button::Style::default()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Open, Borderless Bottom Transport (floating directly over living liquid light)
// ---------------------------------------------------------------------------

fn bottom_transport<'a>(
    state: &'a UiState,
    dark: Palette,
    metrics: StageMetrics,
) -> Element<'a, UiMessage> {
    let resting = state.stage.resting;
    let chrome = chrome_palette(dark, resting);
    let alpha_scale = if resting { RESTING_CHROME_ALPHA } else { 1.0 };

    let has_track = state.player.track.is_some();
    let is_live = state.player.track.as_ref().is_some_and(|t| t.is_live);

    let elapsed_secs = state.effective_position();
    let duration_secs = state.player.duration_secs;

    // Full-width sleek SeekBar floating cleanly directly over the liquid light.
    let scrub = seek_bar(
        SeekBarProps {
            position_secs: if is_live { 0.0 } else { elapsed_secs },
            duration_secs: if is_live { 0.0 } else { duration_secs },
            disabled: !has_track || is_live,
            loop_a: if is_live { None } else { state.sound.loop_a },
            loop_b: if is_live { None } else { state.sound.loop_b },
            show_hover_time: !resting && !is_live,
            height: 22.0,
            palette: chrome,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    );

    // Left cluster: Borderless Like + tabular timestamp (or crisp red LIVE badge).
    let current_like = state
        .player
        .track
        .as_ref()
        .map_or(LikeStatus::Indifferent, |t| {
            state.effective_like(&t.id, t.like_status)
        });
    let liked = current_like == LikeStatus::Like;

    let like_btn = stage_borderless_icon_button(
        icons::heart(20.0, if liked { chrome.accent } else { chrome.ink2 }).into(),
        40.0,
        liked,
        chrome,
        alpha_scale,
        has_track.then_some(UiMessage::ToggleLikeCurrent),
    );

    let time_readout: Element<'a, UiMessage> = if is_live {
        let live_dot = container(space())
            .width(Length::Fixed(6.0))
            .height(Length::Fixed(6.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(chrome.danger)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(3.0),
                },
                ..container::Style::default()
            });

        row![
            live_dot,
            text("LIVE")
                .size(11.5)
                .font(FONT_BOLD)
                .color(chrome.danger)
                .wrapping(text::Wrapping::None),
            text("·").size(12.5).color(chrome.ink3),
            text(clock(elapsed_secs))
                .size(12.5)
                .font(Font::MONOSPACE)
                .color(chrome.ink2)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center)
        .into()
    } else {
        text(format!(
            "{} / {}",
            clock(elapsed_secs),
            clock(duration_secs)
        ))
        .size(12.5)
        .font(Font::MONOSPACE)
        .color(chrome.ink2)
        .wrapping(text::Wrapping::None)
        .into()
    };

    let left_group = container(
        row![like_btn, time_readout]
            .spacing(10.0)
            .align_y(Alignment::Center),
    )
    .width(Length::FillPortion(1))
    .align_x(Horizontal::Left);

    // Center transport cluster: Shuffle, Prev, crisp white 52px Play disc, Next, Repeat.
    let shuffle_active = state.player.shuffle;
    let shuffle_btn = stage_borderless_icon_button(
        icons::shuffle(
            18.5,
            if shuffle_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        40.0,
        shuffle_active,
        chrome,
        alpha_scale,
        Some(UiMessage::ToggleShuffle),
    );

    let prev_btn = stage_borderless_icon_button(
        solid_skip_prev_glyph(22.5, chrome.ink),
        42.0,
        false,
        chrome,
        alpha_scale,
        has_track.then_some(UiMessage::PreviousTrack),
    );

    let play_btn = dock_play_button(
        state.is_playing(),
        52.0,
        chrome,
        Some(UiMessage::TogglePlayPause),
    );

    let next_btn = stage_borderless_icon_button(
        solid_skip_next_glyph(22.5, chrome.ink),
        42.0,
        false,
        chrome,
        alpha_scale,
        has_track.then_some(UiMessage::NextTrack),
    );

    let repeat_active = state.player.repeat != RepeatMode::None;
    let repeat_icon: Element<'a, UiMessage> = match state.player.repeat {
        RepeatMode::One => icons::repeat_one(18.5, chrome.accent).into(),
        RepeatMode::All => icons::repeat(18.5, chrome.accent).into(),
        RepeatMode::None => icons::repeat(18.5, chrome.ink2).into(),
    };
    let repeat_btn = stage_borderless_icon_button(
        repeat_icon,
        40.0,
        repeat_active,
        chrome,
        alpha_scale,
        Some(UiMessage::CycleRepeat),
    );

    let center_gap = if metrics.viewport_w >= 800.0 {
        14.0
    } else {
        8.0
    };
    let center_group = row![shuffle_btn, prev_btn, play_btn, next_btn, repeat_btn]
        .spacing(center_gap)
        .align_y(Alignment::Center);

    // Right group: Sound Panel + Volume mute + hover-only-knob Volume slider.
    let sound_active =
        state.sound.open || state.config.sound.equaliser || state.sound.loop_a.is_some();
    let sound_btn = stage_borderless_icon_button(
        icons::sliders(
            18.5,
            if sound_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        40.0,
        sound_active,
        chrome,
        alpha_scale,
        Some(UiMessage::ToggleSoundPanel),
    );

    let effective_vol = if state.player.muted {
        0.0
    } else {
        sanitize_unit(state.player.volume)
    };
    let vol_icon: Element<'a, UiMessage> = if effective_vol <= 0.001 {
        icons::volume_mute(18.5, chrome.ink2).into()
    } else if effective_vol < 0.5 {
        icons::volume_low(18.5, chrome.ink2).into()
    } else {
        icons::volume_high(18.5, chrome.ink2).into()
    };
    let mute_btn = stage_borderless_icon_button(
        vol_icon,
        38.0,
        state.player.muted,
        chrome,
        alpha_scale,
        Some(UiMessage::ToggleMute),
    );

    let volume_slider = container(stage_volume_slider(effective_vol, chrome, alpha_scale))
        .width(Length::Fixed(metrics.volume_slider_w));

    let right_group = container(
        row![sound_btn, mute_btn, volume_slider]
            .spacing(8.0)
            .align_y(Alignment::Center),
    )
    .width(Length::FillPortion(1))
    .align_x(Horizontal::Right);

    let transport_row = row![left_group, center_group, right_group]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    container(
        column![scrub, transport_row]
            .spacing(10.0)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 14.0,
        right: metrics.stage_pad,
        bottom: 26.0,
        left: metrics.stage_pad,
    })
    .into()
}

/// Sleek Stage volume slider whose circular white knob stays hidden at rest and
/// appears smoothly on hover or drag (matching `Slider.vue` and `SeekBar`).
fn stage_volume_slider<'a>(
    value: f32,
    chrome: Palette,
    alpha_scale: f32,
) -> Element<'a, UiMessage> {
    let safe_val = sanitize_unit(value);
    let s = sanitize_unit(alpha_scale);

    slider(0.0_f32..=1.0_f32, safe_val, UiMessage::SetVolume)
        .step(0.01_f32)
        .width(Length::Fill)
        .height(18.0)
        .on_release(UiMessage::CommitVolume)
        .style(move |_theme: &Theme, status| {
            let (rail_w, filled, unfilled, knob_radius, knob_bg) = match status {
                slider::Status::Active => (
                    4.0_f32,
                    chrome.ink,
                    chrome.ink.scale_alpha(0.18),
                    6.0_f32,
                    Color::TRANSPARENT,
                ),
                slider::Status::Hovered => (
                    5.0_f32,
                    chrome.accent,
                    chrome.ink.scale_alpha(0.24),
                    6.0_f32,
                    Color::from_rgba(1.0, 1.0, 1.0, s),
                ),
                slider::Status::Dragged => (
                    5.0_f32,
                    chrome.accent,
                    chrome.ink.scale_alpha(0.24),
                    6.5_f32,
                    Color::from_rgba(1.0, 1.0, 1.0, s),
                ),
            };

            slider::Style {
                rail: slider::Rail {
                    backgrounds: (filled.into(), unfilled.into()),
                    width: rail_w,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: (rail_w * 0.5).into(),
                    },
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle {
                        radius: knob_radius,
                    },
                    background: knob_bg.into(),
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                },
            }
        })
        .into()
}

// ---------------------------------------------------------------------------
// Layer 2: Frosted Dark Right-Hand Queue Drawer (360px, #141112 @ 0.95, 18px)
// ---------------------------------------------------------------------------

fn queue_drawer<'a>(
    state: &'a UiState,
    dark: Palette,
    metrics: StageMetrics,
) -> Element<'a, UiMessage> {
    let queue = &state.player.queue;
    let current_idx = state.player.current_index.filter(|&i| i < queue.len());
    let upcoming_start = current_idx.map_or(0, |i| i + 1);
    let upcoming_count = queue.len().saturating_sub(upcoming_start);

    let count_caption = match upcoming_count {
        0 => "Empty".to_owned(),
        1 => "1 upcoming".to_owned(),
        n => format!("{n} upcoming"),
    };

    let header = row![
        column![
            text("Up next").size(16.0).font(FONT_BOLD).color(dark.ink),
            text(count_caption).size(12.0).color(dark.ink3),
        ]
        .spacing(2.0)
        .width(Length::Fill),
        icon_button(
            icons::close(17.0, dark.ink2).into(),
            36.0,
            false,
            dark,
            Some(UiMessage::StageToggleQueueDrawer),
        ),
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let body: Element<'a, UiMessage> = if queue.is_empty() {
        container(
            column![
                icons::list_music(28.0, dark.ink3),
                text("Queue is empty")
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(dark.ink2),
                text("Play an album, playlist, or radio mix to see upcoming tracks here.")
                    .size(12.5)
                    .color(dark.ink3)
                    .align_x(Horizontal::Center)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(8.0)
            .align_x(Alignment::Center)
            .max_width(240.0),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .padding(20.0)
        .into()
    } else {
        let mut list: Column<'a, UiMessage> = Column::new().spacing(4.0).width(Length::Fill);

        if let Some(curr_idx) = current_idx {
            list = list.push(drawer_section_label("NOW PLAYING", dark));
            list = list.push(queue_drawer_row(
                &queue[curr_idx],
                curr_idx,
                true,
                state.is_playing(),
                state.anim_time,
                &state.images,
                dark,
            ));

            if upcoming_start < queue.len() {
                list = list.push(container(drawer_section_label("UP NEXT", dark)).padding(
                    Padding {
                        top: 12.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    },
                ));
            }
        }

        if upcoming_start < queue.len() {
            for (offset, item) in queue[upcoming_start..].iter().enumerate() {
                let abs_idx = upcoming_start + offset;
                list = list.push(queue_drawer_row(
                    item,
                    abs_idx,
                    false,
                    false,
                    state.anim_time,
                    &state.images,
                    dark,
                ));
            }
        } else if current_idx.is_some() {
            list = list.push(
                container(
                    text("No more upcoming tracks in this queue.")
                        .size(12.5)
                        .color(dark.ink3)
                        .wrapping(text::Wrapping::WordOrGlyph),
                )
                .padding(Padding {
                    top: 14.0,
                    right: 8.0,
                    bottom: 8.0,
                    left: 8.0,
                }),
            );
        }

        scrollable(container(list).padding(Padding {
            top: 2.0,
            right: 10.0,
            bottom: 14.0,
            left: 10.0,
        }))
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(5.0)
                .scroller_width(5.0)
                .margin(2.0),
        ))
        .style(theme::subtle_scrollable_style(dark))
        .into()
    };

    let drawer_w = (metrics.viewport_w - 40.0).clamp(240.0, QUEUE_DRAWER_WIDTH);

    let drawer_panel = container(
        column![
            container(header).padding(Padding {
                top: 14.0,
                right: 12.0,
                bottom: 8.0,
                left: 18.0,
            }),
            body,
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fixed(drawer_w))
    .height(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        text_color: Some(dark.ink),
        background: Some(Background::Color(Color::from_rgba(
            20.0 / 255.0,
            17.0 / 255.0,
            18.0 / 255.0,
            0.95,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.09),
            width: 1.0,
            radius: border::radius(18.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.54),
            offset: Vector::new(0.0, 18.0),
            blur_radius: 50.0,
        },
        ..container::Style::default()
    });

    container(opaque(
        mouse_area(drawer_panel).on_move(|_| UiMessage::StagePointerActivity),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Horizontal::Right)
    .align_y(Vertical::Top)
    .padding(Padding {
        top: 64.0,
        right: 20.0,
        bottom: 144.0,
        left: 0.0,
    })
    .into()
}

fn drawer_section_label<'a>(label: &'static str, dark: Palette) -> Element<'a, UiMessage> {
    container(text(label).size(10.5).font(FONT_SEMIBOLD).color(dark.ink3))
        .padding(Padding {
            top: 2.0,
            right: 8.0,
            bottom: 4.0,
            left: 8.0,
        })
        .into()
}

fn queue_drawer_row<'a>(
    item: &'a QueueItem,
    index: usize,
    is_current: bool,
    is_playing: bool,
    anim_time: f32,
    images: &'a ImageCache,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let track = &item.track;
    let thumb_url = track_cover_url(track, images);
    let art = cover(thumb_url, 42.0, 8.0, false, images, dark);

    let title_str = truncate_chars(&track.title, 34);
    let artist_str = truncate_chars(&track_artist_line(track), 36);

    let title_color = if is_current { dark.accent } else { dark.ink };
    let text_col = column![
        text(title_str)
            .size(13.5)
            .font(if is_current {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
        text(artist_str)
            .size(12.0)
            .color(dark.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(2.0)
    .width(Length::Fill);

    let trailing: Element<'a, UiMessage> = if is_current {
        playing_bars(anim_time * 3.2, is_playing, dark.accent, 14.0)
    } else if track.duration_seconds > 0 {
        text(clock(f64::from(track.duration_seconds)))
            .size(12.0)
            .font(Font::MONOSPACE)
            .color(dark.ink3)
            .wrapping(text::Wrapping::None)
            .into()
    } else {
        space().width(Length::Shrink).into()
    };

    let content = row![art, text_col, trailing]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    button(content)
        .width(Length::Fill)
        .padding([8.0, 8.0])
        .on_press(UiMessage::PlayQueueIndex(index))
        .style(queue_row_button_style(dark, is_current))
        .into()
}

// ---------------------------------------------------------------------------
// Custom Widgets: StageTopBar & ViewportFadeLine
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

/// Computes the per-line edge fade alpha inside a clipped lyrics viewport:
/// - Returns `0.0` whenever any part of `bounds` crosses `viewport`'s top or
///   bottom boundary (eliminating horizontally sliced glyphs).
/// - Smoothly tapers opacity through top (`16%`) and bottom (`24%`) fade zones
///   matching `LyricsView.vue`'s `mask-image: linear-gradient(...)`.
fn viewport_edge_fade_alpha(bounds: Rectangle, viewport: Rectangle, keep_focus: bool) -> f32 {
    if !viewport.height.is_finite()
        || viewport.height <= 40.0
        || !bounds.height.is_finite()
        || bounds.height <= 0.0
    {
        return 1.0;
    }

    let vp_top = viewport.y;
    let vp_bottom = viewport.y + viewport.height;
    let line_top = bounds.y;
    let line_bottom = bounds.y + bounds.height;

    if line_top < vp_top - 0.5 || line_bottom > vp_bottom + 0.5 {
        return 0.0;
    }

    let top_clear = (line_top - vp_top).max(0.0);
    let bottom_clear = (vp_bottom - line_bottom).max(0.0);

    let fade_top = (viewport.height * 0.16).clamp(32.0, 108.0);
    let fade_bottom = (viewport.height * 0.20).clamp(44.0, 128.0);

    let top_alpha = smoothstep(0.0, fade_top, top_clear);
    let bottom_alpha = smoothstep(0.0, fade_bottom, bottom_clear);
    let alpha = top_alpha.min(bottom_alpha);

    if keep_focus {
        if top_clear >= 16.0 && bottom_clear >= 16.0 {
            1.0
        } else {
            alpha.max(0.84)
        }
    } else {
        alpha
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Transparent wrapper around a lyric text element that modulates its text
/// opacity according to [`viewport_edge_fade_alpha`], creating a seam-free
/// masked fade over `FlowShader` without dark overlay bands or clipped text.
struct ViewportFadeLine<'a, M> {
    content: Element<'a, M>,
    keep_focus: bool,
    override_color: Option<Color>,
}

impl<'a, M> ViewportFadeLine<'a, M> {
    fn new(
        content: impl Into<Element<'a, M>>,
        keep_focus: bool,
        override_color: Option<Color>,
    ) -> Self {
        Self {
            content: content.into(),
            keep_focus,
            override_color,
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for ViewportFadeLine<'_, M> {
    fn tag(&self) -> tree::Tag {
        struct ViewportFadeLineTag;
        tree::Tag::of::<ViewportFadeLineTag>()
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

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        let edge_alpha = viewport_edge_fade_alpha(layout.bounds(), *viewport, self.keep_focus);
        if edge_alpha <= 0.01 {
            return;
        }
        let base_color = self.override_color.unwrap_or(style.text_color);
        let faded_style = renderer::Style {
            text_color: base_color.scale_alpha(edge_alpha),
        };
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &faded_style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: 'a> From<ViewportFadeLine<'a, M>> for Element<'a, M> {
    fn from(line: ViewportFadeLine<'a, M>) -> Self {
        Self::new(line)
    }
}

// ---------------------------------------------------------------------------
// Palette & Borderless Styling Helpers
// ---------------------------------------------------------------------------

fn hidden_scrollable_style() -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let empty_rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
        },
    };
    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        shadow: Shadow::default(),
        icon: Color::TRANSPARENT,
    };

    move |_theme, _status| scrollable::Style {
        container: container::Style::default(),
        vertical_rail: empty_rail,
        horizontal_rail: empty_rail,
        gap: None,
        auto_scroll,
    }
}

fn chrome_palette(dark: Palette, resting: bool) -> Palette {
    if resting {
        dim_palette(dark, RESTING_CHROME_ALPHA)
    } else {
        dark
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

fn inline_link_button_style(
    rest: Color,
    hover: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, fg) = match status {
            button::Status::Active => (None, rest),
            button::Status::Hovered => (
                Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))),
                hover,
            ),
            button::Status::Pressed => (
                Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
                hover,
            ),
            button::Status::Disabled => (None, rest.scale_alpha(0.45)),
        };
        button::Style {
            background: bg,
            text_color: fg,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(6.0),
            },
            ..button::Style::default()
        }
    }
}

fn queue_row_button_style(
    p: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(11.0),
        };
        if is_current {
            let bg = match status {
                button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.20),
                _ => Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.accent,
                border,
                ..button::Style::default()
            }
        } else {
            let bg = match status {
                button::Status::Active => None,
                button::Status::Hovered => {
                    Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.08)))
                }
                button::Status::Pressed => {
                    Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14)))
                }
                button::Status::Disabled => None,
            };
            button::Style {
                background: bg,
                text_color: p.ink,
                border,
                ..button::Style::default()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Data & Formatting Helpers
// ---------------------------------------------------------------------------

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

fn is_valid_video_frame(frame: &VideoFrame) -> bool {
    if frame.width == 0 || frame.height == 0 {
        return false;
    }
    let expected = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|px| px.checked_mul(4));
    expected == Some(frame.rgba.len())
}

fn track_cover_url<'a>(track: &'a Track, images: &ImageCache) -> Option<&'a str> {
    if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty())
        && images.get(local).is_some()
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
        .find(|t| !t.url.is_empty() && images.get(&t.url).is_some())
    {
        return Some(cached.url.as_str());
    }

    best_thumbnail(&track.thumbnails, 600)
        .or_else(|| track.local_cover_path.as_deref().filter(|s| !s.is_empty()))
}

fn track_artist_line(track: &Track) -> String {
    let names: Vec<&str> = track
        .artists
        .iter()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !names.is_empty() {
        names.join(" · ")
    } else if !track.author.trim().is_empty() {
        track.author.clone()
    } else {
        "Unknown artist".to_owned()
    }
}

fn format_codec_display(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("opus") {
        "Opus".to_owned()
    } else if lower.contains("mp4a") || lower.contains("aac") {
        "AAC".to_owned()
    } else if lower.contains("flac") {
        "FLAC".to_owned()
    } else if lower.contains("vorbis") {
        "Vorbis".to_owned()
    } else if lower.contains("mp3") {
        "MP3".to_owned()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

fn format_quality_badge(codec: Option<&str>, bitrate_kbps: Option<u32>) -> Option<String> {
    let clean_codec = codec.map(format_codec_display).filter(|s| !s.is_empty());
    let clean_bitrate = bitrate_kbps.filter(|&b| b > 0);

    match (clean_codec, clean_bitrate) {
        (Some(c), Some(b)) => Some(format!("{c} · {b} kbps")),
        (Some(c), None) => Some(c),
        (None, Some(b)) => Some(format!("{b} kbps")),
        (None, None) => None,
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{LyricLine, Thumbnail};

    #[test]
    fn metrics_split_responsively_at_900px_threshold() {
        let wide = StageMetrics::compute(1920.0, 1080.0, true);
        assert!(wide.side_by_side);
        assert!(wide.art_size >= 240.0 && wide.art_size <= 440.0);
        assert!(wide.video_w > 0.0 && wide.video_h > 0.0);

        let threshold = StageMetrics::compute(900.0, 720.0, true);
        assert!(threshold.side_by_side);

        let narrow = StageMetrics::compute(899.0, 720.0, true);
        assert!(!narrow.side_by_side);
        assert!(narrow.art_size >= 116.0 && narrow.art_size <= 210.0);

        let no_lyrics = StageMetrics::compute(1920.0, 1080.0, false);
        assert!(!no_lyrics.side_by_side);
        assert!(no_lyrics.art_size >= 300.0);

        // Non-finite dimensions fall back safely without panicking.
        let fallback = StageMetrics::compute(f32::NAN, -10.0, true);
        assert!(fallback.side_by_side);
        assert!(fallback.art_size.is_finite() && fallback.art_size > 0.0);
    }

    #[test]
    fn viewport_edge_fade_prevents_sliced_lines_and_softens_edges() {
        let vp = Rectangle {
            x: 0.0,
            y: 100.0,
            width: 600.0,
            height: 600.0,
        };

        // Middle line stays fully opaque.
        let mid = Rectangle {
            x: 0.0,
            y: 350.0,
            width: 500.0,
            height: 40.0,
        };
        assert_eq!(viewport_edge_fade_alpha(mid, vp, false), 1.0);

        // Line extending past bottom clip edge returns 0.0 (never sliced horizontally).
        let sliced_bottom = Rectangle {
            x: 0.0,
            y: 670.0,
            width: 500.0,
            height: 60.0,
        };
        assert_eq!(viewport_edge_fade_alpha(sliced_bottom, vp, false), 0.0);

        // Line extending above top clip edge returns 0.0 (never sliced at top).
        let sliced_top = Rectangle {
            x: 0.0,
            y: 80.0,
            width: 500.0,
            height: 40.0,
        };
        assert_eq!(viewport_edge_fade_alpha(sliced_top, vp, false), 0.0);

        // Line cleanly inside bottom fade band tapers smoothly between 0 and 1.
        let near_bottom = Rectangle {
            x: 0.0,
            y: 600.0,
            width: 500.0,
            height: 40.0,
        };
        let faded = viewport_edge_fade_alpha(near_bottom, vp, false);
        assert!(faded > 0.0 && faded < 1.0);

        // Active line fully inside bounds keeps strong readability.
        assert!(viewport_edge_fade_alpha(near_bottom, vp, true) >= 0.9);
    }

    #[test]
    fn dim_palette_reduces_alpha_cleanly_while_forced_dark_stays_dark() {
        let dark = Palette::forced_dark(Seed::DEFAULT);
        assert!(dark.dark);
        let dimmed = dim_palette(dark, RESTING_CHROME_ALPHA);
        assert!(dimmed.dark);
        assert!(dimmed.ink.a < dark.ink.a);
        assert!(dimmed.well.a < dark.well.a);
        assert!(dimmed.accent.a < dark.accent.a);
    }

    #[test]
    fn quality_badge_and_video_frame_validation() {
        assert_eq!(
            format_quality_badge(Some("opus"), Some(256)),
            Some("Opus · 256 kbps".to_owned())
        );
        assert_eq!(
            format_quality_badge(Some("aac"), None),
            Some("AAC".to_owned())
        );
        assert_eq!(
            format_quality_badge(None, Some(256)),
            Some("256 kbps".to_owned())
        );
        assert_eq!(format_quality_badge(Some("  "), Some(0)), None);

        let ok_frame = VideoFrame {
            width: 4,
            height: 2,
            pts_secs: 0.0,
            rgba: std::sync::Arc::from(vec![255_u8; 4 * 2 * 4]),
        };
        assert!(is_valid_video_frame(&ok_frame));

        let bad_frame = VideoFrame {
            width: 4,
            height: 2,
            pts_secs: 0.0,
            rgba: std::sync::Arc::from(vec![255_u8; 8]),
        };
        assert!(!is_valid_video_frame(&bad_frame));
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
            for vinyl_mode in [true, false] {
                for show_lyrics in [true, false] {
                    for show_queue in [false, true] {
                        state.stage.resting = resting;
                        state.stage.vinyl_mode = vinyl_mode;
                        state.stage.show_lyrics = show_lyrics;
                        state.stage.show_queue_drawer = show_queue;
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
        state.stage.show_lyrics = true;
        let _live_plain = stage_view(&state);
    }
}

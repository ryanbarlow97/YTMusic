//! Fullscreen immersive Stage view for `ytmusic-ui`.
//!
//! Renders a forced-dark experience layered over the living `FlowShader`
//! backdrop with:
//! - Auto-dimming top bar & bottom transport chrome when `state.stage.resting`
//!   (without ever hiding or collapsing the main Stage visual showcase or lyrics).
//! - Responsive center showcase supporting Live 16:9 Video, Spinning Vinyl
//!   (`RecordPlayer` + circular center cover), or Elevated Album Sleeve, paired
//!   side-by-side with full-height synced lyrics when wide enough.
//! - Optional frosted dark right-hand Queue drawer (`width(340.0)`) with
//!   click-to-play upcoming tracks.

use iced::alignment::{Horizontal, Vertical};
use iced::border;
use iced::font;
use iced::gradient;
use iced::widget::{
    Column, Row, Stack, button, column, container, image, mouse_area, opaque, row, rule,
    scrollable, space, stack, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Gradient, Length, Padding,
    Radians, Shadow, Theme, Vector,
};
use ytmusic_audio::VideoFrame;
use ytmusic_core::{LikeStatus, QueueItem, RepeatMode, Track, VideoType, best_thumbnail, clock};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::shaders::{FlowShader, flow_widget};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::canvas::{RecordPlayerProps, record_player};
use crate::widgets::controls::{
    SeekBarProps, icon_button, play_disc_button, seek_bar, styled_slider,
};
use crate::widgets::media::{cover, fit_title, playing_bars};

/// Stable scrollable widget ID for Stage synced lyrics auto-scrolling.
pub const STAGE_LYRICS_SCROLL_ID: &str = "ytmusic-stage-lyrics-scroll";

const QUEUE_DRAWER_WIDTH: f32 = 340.0;
const SIDE_BY_SIDE_MIN_WIDTH: f32 = 900.0;
const TOP_BAR_PILL_LABEL_MIN_WIDTH: f32 = 1040.0;
const RESTING_CHROME_ALPHA: f32 = 0.28;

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

/// Computed responsive layout metrics for the Stage showcase.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StageMetrics {
    viewport_w: f32,
    viewport_h: f32,
    side_by_side: bool,
    show_pill_labels: bool,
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
        let show_pill_labels = vw >= TOP_BAR_PILL_LABEL_MIN_WIDTH;

        // Reserve fixed height for top bar (~68px), bottom transport (~136px), and padding (~32px).
        let avail_h = (vh - 236.0).max(220.0);
        let horiz_pad = if vw >= 1100.0 { 96.0 } else { 48.0 };
        let inner_w = (vw - horiz_pad).max(280.0);

        let (art_size, video_w, video_h, meta_max_w) = if side_by_side {
            let left_col_w = ((inner_w - 48.0) * 0.44).max(240.0);
            let max_art_h = (avail_h - 118.0).max(180.0);
            let art = max_art_h.min(left_col_w).clamp(180.0, 440.0).round();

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
            // Narrow window with lyrics stacked beneath compact artwork so lyrics NEVER collapses.
            let max_art_h = (avail_h * 0.34 - 44.0).max(116.0);
            let art = max_art_h.min(inner_w * 0.56).clamp(116.0, 210.0).round();

            let max_vh = (avail_h * 0.32).clamp(110.0, 220.0);
            let vw_fit = (max_vh * 16.0 / 9.0).min(inner_w);
            let vh_final = (vw_fit * 9.0 / 16.0).round();

            (art, vw_fit.round(), vh_final, inner_w.clamp(240.0, 560.0))
        } else {
            // Centered single-column showcase with lyrics hidden.
            let max_art_h = (avail_h - 120.0).max(200.0);
            let art = max_art_h.min(inner_w).clamp(200.0, 470.0).round();

            let max_vh = (avail_h - 120.0).max(180.0);
            let raw_vw = inner_w.clamp(300.0, 800.0);
            let vh_fit = (raw_vw * 9.0 / 16.0).min(max_vh);
            let vw_fit = (vh_fit * 16.0 / 9.0).min(inner_w);
            let vh_final = (vw_fit * 9.0 / 16.0).round();

            (art, vw_fit.round(), vh_final, inner_w.clamp(280.0, 660.0))
        };

        let volume_slider_w = if vw >= 920.0 {
            112.0
        } else if vw >= 720.0 {
            84.0
        } else {
            64.0
        };

        Self {
            viewport_w: vw,
            viewport_h: vh,
            side_by_side,
            show_pill_labels,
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
/// Mode settings can never reduce contrast over the dark ambient shader.
pub fn stage_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let dark = Palette::forced_dark(state.track_seed);
    let metrics =
        StageMetrics::compute(state.viewport_w, state.viewport_h, state.stage.show_lyrics);

    // Layer 0: Full-bleed living light WGSL backdrop.
    let backdrop = flow_widget(FlowShader {
        colors_a: state.stage.prev_glow,
        colors_b: state.stage.target_glow,
        blend: state.stage.glow_blend,
        time: state.anim_time,
        bass: state.spectrum.kick,
        energy: state.spectrum.rms,
        dark: true,
    });

    // Layer 1: Foreground Stage chrome + center visual/lyrics showcase.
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

    // Layer 2: Optional frosted dark right-hand Queue drawer.
    if state.stage.show_queue_drawer {
        layers = layers.push(queue_drawer(state, dark));
    }

    layers.width(Length::Fill).height(Length::Fill).into()
}

// ---------------------------------------------------------------------------
// Top Bar (subtly dimmed ONLY when `state.stage.resting`)
// ---------------------------------------------------------------------------

fn top_bar<'a>(state: &'a UiState, dark: Palette, metrics: StageMetrics) -> Element<'a, UiMessage> {
    let resting = state.stage.resting;
    let chrome = chrome_palette(dark, resting);
    let alpha_scale = if resting { RESTING_CHROME_ALPHA } else { 1.0 };

    let source_caption = build_source_caption(state, chrome);

    let video_active = state.stage.show_video;
    let vinyl_active = state.stage.vinyl_mode;
    let lyrics_active = state.stage.show_lyrics;
    let queue_active = state.stage.show_queue_drawer;

    let vinyl_label = if vinyl_active { "Vinyl" } else { "Sleeve" };
    let vinyl_btn = stage_toggle_button(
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
        metrics.show_pill_labels,
        vinyl_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleVinyl,
    );

    let video_btn = stage_toggle_button(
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
        metrics.show_pill_labels,
        video_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleVideo,
    );

    let lyrics_btn = stage_toggle_button(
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
        metrics.show_pill_labels,
        lyrics_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleLyrics,
    );

    let queue_btn = stage_toggle_button(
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
        metrics.show_pill_labels,
        queue_active,
        chrome,
        alpha_scale,
        UiMessage::StageToggleQueueDrawer,
    );

    let exit_btn = button(container(icons::minimize(17.0, chrome.ink)).center(Length::Fill))
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0.0)
        .on_press(UiMessage::OpenStage(false))
        .style(stage_glass_circle_style(chrome, alpha_scale));

    let right_controls = row![vinyl_btn, video_btn, lyrics_btn, queue_btn, exit_btn]
        .spacing(8.0)
        .align_y(Alignment::Center);

    let bar_row = row![
        container(source_caption)
            .width(Length::Fill)
            .align_y(Vertical::Center),
        right_controls,
    ]
    .spacing(16.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let scrim_alpha = if resting { 0.14 } else { 0.34 };
    let pad_x = if metrics.viewport_w >= 1100.0 {
        28.0
    } else {
        18.0
    };

    container(bar_row)
        .width(Length::Fill)
        .height(Length::Fixed(68.0))
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 12.0,
            right: pad_x,
            bottom: 8.0,
            left: pad_x,
        })
        .style(move |_theme: &Theme| {
            let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
                .add_stop(0.0, Color::from_rgba(0.0, 0.0, 0.0, scrim_alpha))
                .add_stop(1.0, Color::TRANSPARENT);
            container::Style {
                background: Some(Background::Gradient(Gradient::Linear(grad))),
                ..container::Style::default()
            }
        })
        .into()
}

fn build_source_caption<'a>(state: &'a UiState, chrome: Palette) -> Element<'a, UiMessage> {
    let Some(track) = state.player.track.as_ref() else {
        return column![
            text("STAGE")
                .size(10.5)
                .font(FONT_SEMIBOLD)
                .color(chrome.ink3),
            text("Nothing playing")
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(chrome.ink2),
        ]
        .spacing(2.0)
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
                .size(13.5)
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
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(chrome.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None)
                .into()
        } else {
            text("Stage")
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(chrome.ink2)
                .into()
        };

    column![
        text(eyebrow)
            .size(10.5)
            .font(FONT_SEMIBOLD)
            .color(chrome.ink3),
        caption_label,
    ]
    .spacing(2.0)
    .into()
}

#[allow(clippy::too_many_arguments)]
fn stage_toggle_button<'a>(
    icon: Element<'a, UiMessage>,
    label: &'static str,
    show_label: bool,
    active: bool,
    chrome: Palette,
    alpha_scale: f32,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    if show_label {
        let label_color = if active { chrome.accent } else { chrome.ink };
        let content = row![
            icon,
            text(label)
                .size(12.5)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .color(label_color)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center);

        button(content)
            .height(Length::Fixed(36.0))
            .padding([0.0, 14.0])
            .on_press(on_press)
            .style(stage_glass_pill_style(chrome, active, alpha_scale))
            .into()
    } else {
        button(container(icon).center(Length::Fill))
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(36.0))
            .padding(0.0)
            .on_press(on_press)
            .style(stage_glass_pill_style(chrome, active, alpha_scale))
            .into()
    }
}

// ---------------------------------------------------------------------------
// Center Stage Showcase (NEVER hidden or dimmed by `resting`)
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
            let pad_x = if metrics.viewport_w >= 1240.0 {
                48.0
            } else {
                28.0
            };

            let left_col = container(showcase)
                .width(Length::FillPortion(5))
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center);

            let right_col = container(lyrics_panel)
                .width(Length::FillPortion(6))
                .height(Length::Fill);

            container(
                row![left_col, right_col]
                    .spacing(36.0)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 8.0,
                right: pad_x,
                bottom: 8.0,
                left: pad_x,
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
                right: 32.0,
                bottom: 8.0,
                left: 32.0,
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
        live_video_canvas(frame, metrics.video_w, metrics.video_h, dark)
    } else if state.stage.vinyl_mode {
        vinyl_showcase(state, thumb_url, metrics.art_size, dark)
    } else {
        sleeve_showcase(thumb_url, metrics.art_size, &state.images, dark)
    };

    let metadata = track_metadata_block(state, dark, metrics.meta_max_w);
    let compact = !metrics.side_by_side && state.stage.show_lyrics;

    column![media_visual, metadata]
        .spacing(if compact { 12.0 } else { 22.0 })
        .align_x(Alignment::Center)
        .width(Length::Shrink)
        .into()
}

fn live_video_canvas<'a>(
    frame: &'a VideoFrame,
    width: f32,
    height: f32,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let handle = image::Handle::from_rgba(frame.width, frame.height, frame.rgba.as_ref().to_vec());
    let video_img = image(handle)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .content_fit(ContentFit::Cover)
        .border_radius(border::radius(16.0));

    container(video_img)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::BLACK)),
            border: Border {
                color: dark.border_strong,
                width: 1.0,
                radius: border::radius(16.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.56),
                offset: Vector::new(0.0, 18.0),
                blur_radius: 44.0,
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

    let center_art_size = (art_size * 0.48).round().max(48.0);
    let center_cover = cover(
        thumb_url,
        center_art_size,
        center_art_size * 0.5,
        true,
        &state.images,
        dark,
    );

    let framed_label = container(center_cover)
        .width(Length::Fixed(center_art_size))
        .height(Length::Fixed(center_art_size))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                width: 1.5,
                radius: border::radius(center_art_size * 0.5),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.52),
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

    stack![disc, centered_cover]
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
    let sleeve_size = (art_size * 0.84).round().max(96.0);
    let art = cover(thumb_url, sleeve_size, 16.0, false, images, dark);

    container(art)
        .width(Length::Fixed(sleeve_size))
        .height(Length::Fixed(sleeve_size))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(dark.surface)),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
                width: 1.0,
                radius: border::radius(16.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.58),
                offset: Vector::new(0.0, 22.0),
                blur_radius: 48.0,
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
                .size(22.0)
                .font(FONT_BOLD)
                .color(dark.ink),
            text("Pick a track to launch Stage visuals and live lyrics.")
                .size(13.5)
                .color(dark.ink2)
                .align_x(Horizontal::Center),
        ]
        .spacing(6.0)
        .align_x(Alignment::Center)
        .max_width(max_width)
        .into();
    };

    let title_el = container(fit_title(track.title.as_str(), 28.0, 20.0, dark.ink))
        .max_width(max_width)
        .align_x(Horizontal::Center);

    let artists_el = build_artist_links(track, dark, max_width);
    let badges_el = build_quality_badges(state, track, dark);

    let mut meta_col = column![title_el, artists_el]
        .spacing(6.0)
        .align_x(Alignment::Center)
        .max_width(max_width);

    if let Some(badges) = badges_el {
        meta_col = meta_col.push(container(badges).padding(Padding {
            top: 4.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    meta_col.into()
}

fn build_artist_links<'a>(
    track: &'a Track,
    dark: Palette,
    max_width: f32,
) -> Element<'a, UiMessage> {
    if !track.artists.is_empty() {
        let mut artist_row: Row<'a, UiMessage> = Row::new().spacing(2.0).align_y(Alignment::Center);

        let mut shown = 0usize;
        for artist in &track.artists {
            let name = artist.text.trim();
            if name.is_empty() {
                continue;
            }
            if shown > 0 {
                artist_row = artist_row.push(text("·").size(15.0).color(dark.ink3));
            }

            if let Some(browse) = artist.browse.clone() {
                let link_btn = button(
                    text(name)
                        .size(15.0)
                        .font(FONT_MEDIUM)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                )
                .padding([2.0, 5.0])
                .style(inline_link_button_style(dark.ink2, dark.ink))
                .on_press(UiMessage::OpenBrowse(browse));
                artist_row = artist_row.push(link_btn);
            } else {
                artist_row = artist_row.push(
                    container(
                        text(name)
                            .size(15.0)
                            .font(FONT_MEDIUM)
                            .color(dark.ink2)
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
            .size(15.0)
            .font(FONT_MEDIUM)
            .color(dark.ink2)
            .align_x(Horizontal::Center)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .max_width(max_width)
    .align_x(Horizontal::Center)
    .into()
}

fn build_quality_badges<'a>(
    state: &'a UiState,
    track: &'a Track,
    dark: Palette,
) -> Option<Element<'a, UiMessage>> {
    let mut pills: Vec<Element<'a, UiMessage>> = Vec::new();

    if track.is_live {
        pills.push(badge_pill(
            Some(icons::radio(11.5, dark.danger).into()),
            "LIVE".to_owned(),
            dark.danger,
            dark.danger.scale_alpha(0.16),
            dark.danger.scale_alpha(0.36),
        ));
    }

    if state.player.is_local {
        pills.push(badge_pill(
            Some(icons::check_circle(11.5, dark.success).into()),
            "Offline".to_owned(),
            dark.success,
            dark.success.scale_alpha(0.14),
            dark.success.scale_alpha(0.32),
        ));
    } else if state.is_track_downloaded(&track.id) {
        pills.push(badge_pill(
            Some(icons::check_circle(11.5, dark.success).into()),
            "Downloaded".to_owned(),
            dark.ink2,
            dark.ink.scale_alpha(0.08),
            dark.border,
        ));
    }

    if let Some(quality_label) = format_quality_badge(
        state.player.stream_codec.as_deref(),
        state.player.stream_bitrate_kbps,
    ) {
        pills.push(badge_pill(
            None,
            quality_label,
            dark.ink2,
            dark.ink.scale_alpha(0.08),
            dark.border,
        ));
    }

    if state.stage.show_video
        && let Some(vq) = state
            .player
            .stream_video_quality
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        pills.push(badge_pill(
            Some(icons::video(11.5, dark.accent).into()),
            vq.to_owned(),
            dark.ink,
            dark.accent.scale_alpha(0.14),
            dark.accent.scale_alpha(0.32),
        ));
    }

    if state.sound.loop_a.is_some() || state.sound.loop_b.is_some() {
        pills.push(badge_pill(
            None,
            "A–B Loop".to_owned(),
            dark.accent,
            dark.accent.scale_alpha(0.16),
            dark.accent.scale_alpha(0.34),
        ));
    }

    if (state.config.sound.speed - 1.0).abs() > 0.01 {
        pills.push(badge_pill(
            None,
            format!("{:.2}×", state.config.sound.speed),
            dark.accent,
            dark.accent.scale_alpha(0.14),
            dark.accent.scale_alpha(0.32),
        ));
    }

    if pills.is_empty() {
        return None;
    }

    let mut badge_row: Row<'a, UiMessage> = Row::with_capacity(pills.len())
        .spacing(8.0)
        .align_y(Alignment::Center);
    for pill in pills {
        badge_row = badge_row.push(pill);
    }

    Some(
        badge_row
            .wrap()
            .vertical_spacing(6.0)
            .align_x(Horizontal::Center)
            .into(),
    )
}

fn badge_pill<'a>(
    leading_icon: Option<Element<'a, UiMessage>>,
    label: String,
    fg: Color,
    bg: Color,
    rim: Color,
) -> Element<'a, UiMessage> {
    let mut content: Row<'a, UiMessage> = Row::new().spacing(5.0).align_y(Alignment::Center);
    if let Some(icon) = leading_icon {
        content = content.push(icon);
    }
    content = content.push(
        text(label)
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .color(fg)
            .wrapping(text::Wrapping::None),
    );

    container(content)
        .padding([4.0, 10.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: rim,
                width: 1.0,
                radius: border::radius(999.0),
            },
            ..container::Style::default()
        })
        .into()
}

fn lyrics_showcase<'a>(
    state: &'a UiState,
    dark: Palette,
    side_by_side: bool,
) -> Element<'a, UiMessage> {
    let inner_pad = if side_by_side {
        Padding {
            top: 12.0,
            right: 12.0,
            bottom: 12.0,
            left: 16.0,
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
    container(crate::shell::side_panel::lyrics_lines_view(
        state,
        dark,
        true,
        STAGE_LYRICS_SCROLL_ID,
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(inner_pad)
    .into()
}

// ---------------------------------------------------------------------------
// Bottom Transport Controls (gently fades opacity ONLY on `state.stage.resting`)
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

    let elapsed_label = container(
        text(clock(elapsed_secs))
            .size(12.0)
            .font(Font::MONOSPACE)
            .color(chrome.ink2)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(50.0))
    .align_x(Horizontal::Right);

    let scrub = seek_bar(
        SeekBarProps {
            position_secs: elapsed_secs,
            duration_secs,
            disabled: !has_track || is_live,
            loop_a: state.sound.loop_a,
            loop_b: state.sound.loop_b,
            show_hover_time: !resting,
            height: 22.0,
            palette: chrome,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    );

    let total_label = container(if is_live {
        text("LIVE")
            .size(11.5)
            .font(FONT_BOLD)
            .color(chrome.danger)
            .wrapping(text::Wrapping::None)
    } else {
        text(clock(duration_secs))
            .size(12.0)
            .font(Font::MONOSPACE)
            .color(chrome.ink2)
            .wrapping(text::Wrapping::None)
    })
    .width(Length::Fixed(50.0))
    .align_x(Horizontal::Left);

    let seek_row = row![elapsed_label, scrub, total_label]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    // Left feedback controls: Like & Dislike.
    let current_like = state
        .player
        .track
        .as_ref()
        .map_or(LikeStatus::Indifferent, |t| {
            state.effective_like(&t.id, t.like_status)
        });
    let liked = current_like == LikeStatus::Like;
    let disliked = current_like == LikeStatus::Dislike;

    let like_btn = icon_button(
        icons::thumbs_up(18.0, if liked { chrome.accent } else { chrome.ink2 }).into(),
        38.0,
        liked,
        chrome,
        has_track.then_some(UiMessage::ToggleLikeCurrent),
    );
    let dislike_btn = icon_button(
        icons::thumbs_down(18.0, if disliked { chrome.danger } else { chrome.ink2 }).into(),
        38.0,
        disliked,
        chrome,
        has_track.then_some(UiMessage::ToggleDislikeCurrent),
    );

    let left_group = container(
        row![like_btn, dislike_btn]
            .spacing(6.0)
            .align_y(Alignment::Center),
    )
    .width(Length::FillPortion(1))
    .align_x(Horizontal::Left);

    // Center transport cluster: Shuffle, Prev, large 52px Play/Pause disc, Next, Repeat.
    let shuffle_active = state.player.shuffle;
    let shuffle_btn = icon_button(
        icons::shuffle(
            18.0,
            if shuffle_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        38.0,
        shuffle_active,
        chrome,
        Some(UiMessage::ToggleShuffle),
    );

    let prev_btn = icon_button(
        icons::skip_back(22.0, chrome.ink).into(),
        42.0,
        false,
        chrome,
        has_track.then_some(UiMessage::PreviousTrack),
    );

    let play_btn = play_disc_button(
        state.is_playing(),
        52.0,
        chrome,
        Some(UiMessage::TogglePlayPause),
    );

    let next_btn = icon_button(
        icons::skip_forward(22.0, chrome.ink).into(),
        42.0,
        false,
        chrome,
        has_track.then_some(UiMessage::NextTrack),
    );

    let repeat_active = state.player.repeat != RepeatMode::None;
    let repeat_icon: Element<'a, UiMessage> = match state.player.repeat {
        RepeatMode::One => icons::repeat_one(18.0, chrome.accent).into(),
        RepeatMode::All => icons::repeat(18.0, chrome.accent).into(),
        RepeatMode::None => icons::repeat(18.0, chrome.ink2).into(),
    };
    let repeat_btn = icon_button(
        repeat_icon,
        38.0,
        repeat_active,
        chrome,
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

    // Right group: Sound Panel + Volume mute + Volume slider.
    let sound_active =
        state.sound.open || state.config.sound.equaliser || state.sound.loop_a.is_some();
    let sound_btn = icon_button(
        icons::sliders(
            18.0,
            if sound_active {
                chrome.accent
            } else {
                chrome.ink2
            },
        )
        .into(),
        38.0,
        sound_active,
        chrome,
        Some(UiMessage::ToggleSoundPanel),
    );

    let effective_vol = if state.player.muted {
        0.0
    } else {
        sanitize_unit(state.player.volume)
    };
    let vol_icon: Element<'a, UiMessage> = if effective_vol <= 0.001 {
        icons::volume_mute(18.0, chrome.ink2).into()
    } else if effective_vol < 0.5 {
        icons::volume_low(18.0, chrome.ink2).into()
    } else {
        icons::volume_high(18.0, chrome.ink2).into()
    };
    let mute_btn = icon_button(
        vol_icon,
        36.0,
        state.player.muted,
        chrome,
        Some(UiMessage::ToggleMute),
    );

    let volume_slider = container(styled_slider(
        0.0..=1.0,
        effective_vol,
        0.01,
        false,
        chrome,
        UiMessage::SetVolume,
        Some(UiMessage::CommitVolume),
    ))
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

    let glass_bg = Color::from_rgba(dark.well.r, dark.well.g, dark.well.b, 0.58 * alpha_scale);
    let glass_border = dark.border.scale_alpha(alpha_scale);
    let glass_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.34 * alpha_scale),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 28.0,
    };

    let dock_card = container(
        column![seek_row, transport_row]
            .spacing(10.0)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .max_width(1060.0)
    .padding(Padding {
        top: 12.0,
        right: 22.0,
        bottom: 14.0,
        left: 22.0,
    })
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(glass_bg)),
        border: Border {
            color: glass_border,
            width: 1.0,
            radius: border::radius(20.0),
        },
        shadow: glass_shadow,
        ..container::Style::default()
    });

    let pad_x = if metrics.viewport_w >= 1100.0 {
        32.0
    } else {
        18.0
    };

    container(dock_card)
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .padding(Padding {
            top: 8.0,
            right: pad_x,
            bottom: 20.0,
            left: pad_x,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Layer 2: Frosted Dark Right-Hand Queue Drawer (`width(340.0)`)
// ---------------------------------------------------------------------------

fn queue_drawer<'a>(state: &'a UiState, dark: Palette) -> Element<'a, UiMessage> {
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
        icons::list_music(16.0, dark.accent),
        column![
            text("Up next")
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(dark.ink),
            text(count_caption).size(11.5).color(dark.ink3),
        ]
        .spacing(1.0)
        .width(Length::Fill),
        icon_button(
            icons::close(16.0, dark.ink2).into(),
            32.0,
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
                        top: 10.0,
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
            top: 4.0,
            right: 10.0,
            bottom: 12.0,
            left: 8.0,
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

    let drawer_divider = rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
        color: dark.border,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    });

    let drawer_panel = container(
        column![
            container(header).padding(Padding {
                top: 14.0,
                right: 14.0,
                bottom: 12.0,
                left: 16.0,
            }),
            drawer_divider,
            body,
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fixed(QUEUE_DRAWER_WIDTH))
    .height(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        text_color: Some(dark.ink),
        background: Some(Background::Color(Color::from_rgba(
            dark.ground.r,
            dark.ground.g,
            dark.ground.b,
            0.88,
        ))),
        border: Border {
            color: dark.border_strong,
            width: 1.0,
            radius: border::radius(16.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.54),
            offset: Vector::new(-8.0, 12.0),
            blur_radius: 36.0,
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
        top: 16.0,
        right: 16.0,
        bottom: 16.0,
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
    let art = cover(thumb_url, 40.0, 6.0, false, images, dark);

    let title_str = truncate_chars(&track.title, 34);
    let artist_str = truncate_chars(&track_artist_line(track), 36);

    let title_color = if is_current { dark.accent } else { dark.ink };
    let text_col = column![
        text(title_str)
            .size(13.0)
            .font(if is_current {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
        text(artist_str)
            .size(11.5)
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
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(dark.ink3)
            .wrapping(text::Wrapping::None)
            .into()
    } else {
        space().width(Length::Shrink).into()
    };

    let content = row![art, text_col, trailing]
        .spacing(10.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    button(content)
        .width(Length::Fill)
        .padding([7.0, 8.0])
        .on_press(UiMessage::PlayQueueIndex(index))
        .style(queue_row_button_style(dark, is_current))
        .into()
}

// ---------------------------------------------------------------------------
// Palette & Styling Helpers
// ---------------------------------------------------------------------------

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

fn stage_glass_pill_style(
    p: Palette,
    active: bool,
    alpha_scale: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let s = sanitize_unit(alpha_scale);
    move |_theme, status| {
        let radius = border::radius(999.0);
        if active {
            let (bg_a, rim_a) = match status {
                button::Status::Active => (0.20, 0.42),
                button::Status::Hovered => (0.28, 0.56),
                button::Status::Pressed => (0.34, 0.62),
                button::Status::Disabled => (0.08, 0.18),
            };
            button::Style {
                background: Some(Background::Color(p.accent.scale_alpha(bg_a))),
                text_color: p.accent,
                border: Border {
                    color: p.accent.scale_alpha(rim_a),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            }
        } else {
            let (bg_a, rim_a, fg) = match status {
                button::Status::Active => (0.10, 0.16, p.ink),
                button::Status::Hovered => (0.18, 0.28, p.ink),
                button::Status::Pressed => (0.24, 0.34, p.ink),
                button::Status::Disabled => (0.04, 0.08, p.ink3),
            };
            button::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, bg_a * s))),
                text_color: fg,
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, rim_a * s),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            }
        }
    }
}

fn stage_glass_circle_style(
    p: Palette,
    alpha_scale: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let s = sanitize_unit(alpha_scale);
    move |_theme, status| {
        let (bg_a, rim_a) = match status {
            button::Status::Active => (0.12, 0.20),
            button::Status::Hovered => (0.22, 0.34),
            button::Status::Pressed => (0.28, 0.40),
            button::Status::Disabled => (0.05, 0.10),
        };
        button::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, bg_a * s))),
            text_color: p.ink,
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, rim_a * s),
                width: 1.0,
                radius: border::radius(999.0),
            },
            ..button::Style::default()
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
            button::Status::Disabled => (None, rest.scale_alpha(0.5)),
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
        let radius = border::radius(10.0);
        if is_current {
            let bg = match status {
                button::Status::Hovered => p.accent.scale_alpha(0.20),
                button::Status::Pressed => p.accent.scale_alpha(0.26),
                _ => p.accent.scale_alpha(0.14),
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.accent,
                border: Border {
                    color: p.accent.scale_alpha(0.32),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            }
        } else {
            let bg = match status {
                button::Status::Active => None,
                button::Status::Hovered => Some(Background::Color(p.ink.scale_alpha(0.08))),
                button::Status::Pressed => Some(Background::Color(p.ink.scale_alpha(0.14))),
                button::Status::Disabled => None,
            };
            button::Style {
                background: bg,
                text_color: p.ink,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius,
                },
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

fn format_quality_badge(codec: Option<&str>, bitrate_kbps: Option<u32>) -> Option<String> {
    let clean_codec = codec
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase());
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
    use ytmusic_core::Thumbnail;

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
    fn dim_palette_reduces_alpha_cleanly_while_forced_dark_stays_dark() {
        let dark = Palette::forced_dark(Seed::DEFAULT);
        assert!(dark.dark);
        let dimmed = dim_palette(dark, RESTING_CHROME_ALPHA);
        assert!(dimmed.dark);
        assert!(dimmed.ink.a < dark.ink.a);
        assert!(dimmed.accent.a < dark.accent.a);
    }

    #[test]
    fn quality_badge_and_video_frame_validation() {
        assert_eq!(
            format_quality_badge(Some("opus"), Some(160)),
            Some("OPUS · 160 kbps".to_owned())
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
}

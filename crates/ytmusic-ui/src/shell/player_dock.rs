//! Floating frosted-glass Player Dock and responsive narrow-viewport Volume
//! Popover for `ytmusic-ui`.
//!
//! Renders the signature detached `20px`-rounded velvet frosted-glass playback
//! pill (`80px` tall) matching Electron's `PlayerDock.vue` 3-column grid
//! (`minmax(0, 1fr) minmax(0, clamp(260px, 44vw, 640px)) minmax(0, 1fr)`):
//!
//! - **Left (`now`)**: `60×60` rounded (`12px`) cover art with hover expand
//!   overlay (opens Stage), `15px` Mona Sans Bold clickable title with an
//!   inline accent download indicator when playing local files, `13px`
//!   clickable artist links, and borderless Heart + Add-to-playlist controls.
//! - **Center (`centre`)**: Borderless Shuffle, Previous, high-contrast `38px`
//!   circular [`dock_play_button`], Next, Repeat, and a sleek hover-knob seek
//!   bar flanked by `12px` tabular timestamps (or a bold red `LIVE` badge for
//!   live streams).
//! - **Right (`tools`)**: Borderless Lyrics, Up next (Queue), Now playing side
//!   panel toggle, Sound/EQ (accented with optional speed tag or sleep moon
//!   when active), Speaker mute with a sleek hover-knob inline volume slider
//!   (`>= 1040px`) or velvet glass popover (`< 1040px`), and Fullscreen Stage
//!   trigger.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, canvas, container, hover, mouse_area, opaque, space, stack, text,
};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Length, Padding, Pixels, Point,
    Rectangle, Renderer, Shadow, Size, Theme, Vector, border, mouse, touch,
};
use lucide_icons::iced as lc;
use ytmusic_core::{
    BrowseTarget, ItemKind, LikeStatus, PanelTab, RepeatMode, Track, best_thumbnail, clock,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::controls::{self, SeekBarProps, dock_play_button, icon_button, seek_bar};
use crate::widgets::media::cover;

/// Fixed height of the floating detached player dock pill in logical pixels.
pub const PLAYER_DOCK_HEIGHT: f32 = 80.0;

const ULTRA_COMPACT_BREAKPOINT: f32 = 760.0;
const VOLUME_INLINE_BREAKPOINT: f32 = 1040.0;
const WIDE_DOCK_BREAKPOINT: f32 = 1160.0;
const DEFAULT_VIEWPORT_W: f32 = 1380.0;

const COVER_SIZE: f32 = 60.0;
const COMPACT_COVER_SIZE: f32 = 46.0;
const COVER_RADIUS: f32 = 12.0;
const DOCK_RADIUS: f32 = 20.0;
const POPOVER_RADIUS: f32 = 16.0;
const PLAY_DISC_DIAMETER: f32 = 38.0;
const CLOCK_LABEL_WIDTH: f32 = 40.0;
const SEEK_BAR_HEIGHT: f32 = 20.0;
const VOLUME_SLIDER_HEIGHT: f32 = 20.0;
const VOLUME_TRACK_INSET: f32 = 6.5;

const CENTER_CLUSTER_MIN_WIDTH: f32 = 260.0;
const CENTER_CLUSTER_MAX_WIDTH: f32 = 640.0;
const MEDIUM_CENTER_MIN_WIDTH: f32 = 240.0;
const VOLUME_SLIDER_MIN_WIDTH: f32 = 60.0;
const VOLUME_SLIDER_MAX_WIDTH: f32 = 104.0;
const POPOVER_SLIDER_WIDTH: f32 = 148.0;
const POPOVER_PCT_WIDTH: f32 = 38.0;

/// Precomputed responsive 3-column grid metrics matching `PlayerDock.vue`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DockMetrics {
    ultra_compact: bool,
    inline_volume: bool,
    show_extra_tools: bool,
    show_add_playlist: bool,
    pad_left: f32,
    pad_right: f32,
    cluster_gap: f32,
    btn_size: f32,
    /// `Some(px)` yields CSS Grid `[1fr, px, 1fr]`; `None` yields `[1fr, 1fr, auto]`.
    center_w: Option<f32>,
    left_slot_w: f32,
    volume_slider_w: f32,
}

impl DockMetrics {
    fn for_viewport(raw_viewport_w: f32, speed_modified: bool) -> Self {
        let vw = effective_viewport_w(raw_viewport_w);
        let ultra_compact = vw < ULTRA_COMPACT_BREAKPOINT;
        let inline_volume = vw >= VOLUME_INLINE_BREAKPOINT;
        let show_extra_tools = inline_volume;
        let show_add_playlist = inline_volume;

        let pad_left = 10.0;
        let pad_right = if ultra_compact { 10.0 } else { 14.0 };
        let cluster_gap = if ultra_compact {
            10.0
        } else if !inline_volume {
            16.0
        } else {
            24.0
        };
        let btn_size = tool_button_size(vw);
        let speed_extra = if speed_modified { 16.0 } else { 0.0 };

        let dock_w = (vw - 40.0).max(360.0);
        let usable_w = (dock_w - pad_left - pad_right - cluster_gap * 2.0).max(280.0);

        if ultra_compact {
            let right_w = btn_size * 4.0 + 6.0 + speed_extra;
            let left_slot_w = ((usable_w - right_w) * 0.5).max(110.0);
            return Self {
                ultra_compact,
                inline_volume,
                show_extra_tools,
                show_add_playlist,
                pad_left,
                pad_right,
                cluster_gap,
                btn_size,
                center_w: None,
                left_slot_w,
                volume_slider_w: VOLUME_SLIDER_MIN_WIDTH,
            };
        }

        if inline_volume {
            // 6 icon buttons (Lyrics, Queue, Now Playing, Sound, Mute, Stage),
            // 5×2px gaps, volume slider insets + 2px right breathing room.
            let slider_chrome = VOLUME_TRACK_INSET * 2.0 + 2.0;
            let fixed_right_w = btn_size * 6.0 + 10.0 + slider_chrome + speed_extra;
            let min_right_w = fixed_right_w + VOLUME_SLIDER_MIN_WIDTH;

            let desired_center =
                (vw * 0.44).clamp(CENTER_CLUSTER_MIN_WIDTH, CENTER_CLUSTER_MAX_WIDTH);
            let max_center = (usable_w - min_right_w * 2.0).max(CENTER_CLUSTER_MIN_WIDTH);
            let center_w = desired_center.min(max_center).min(usable_w * 0.60);
            let side_w = ((usable_w - center_w) * 0.5).max(0.0);

            let desired_slider =
                (vw * 0.07).clamp(VOLUME_SLIDER_MIN_WIDTH, VOLUME_SLIDER_MAX_WIDTH);
            let volume_slider_w =
                (side_w - fixed_right_w).clamp(VOLUME_SLIDER_MIN_WIDTH, desired_slider);

            return Self {
                ultra_compact,
                inline_volume,
                show_extra_tools,
                show_add_playlist,
                pad_left,
                pad_right,
                cluster_gap,
                btn_size,
                center_w: Some(center_w),
                left_slot_w: side_w,
                volume_slider_w,
            };
        }

        // Medium viewport (760..1040): `minmax(0, 1fr) minmax(0, 38vw) minmax(0, 1fr)`
        let min_right_w = btn_size * 4.0 + 6.0 + speed_extra;
        let desired_center = (vw * 0.38).clamp(MEDIUM_CENTER_MIN_WIDTH, CENTER_CLUSTER_MAX_WIDTH);
        let max_center = (usable_w - min_right_w * 2.0).max(MEDIUM_CENTER_MIN_WIDTH);
        let center_w = desired_center.min(max_center);
        let side_w = ((usable_w - center_w) * 0.5).max(0.0);

        Self {
            ultra_compact,
            inline_volume,
            show_extra_tools,
            show_add_playlist,
            pad_left,
            pad_right,
            cluster_gap,
            btn_size,
            center_w: Some(center_w),
            left_slot_w: side_w,
            volume_slider_w: VOLUME_SLIDER_MIN_WIDTH,
        }
    }
}

/// Renders the `80px`-tall floating `20px`-rounded velvet frosted-glass player
/// dock pill.
pub fn player_dock<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let speed_modified = is_speed_modified(state);
    let metrics = DockMetrics::for_viewport(state.viewport_w, speed_modified);

    let left = build_left_cluster(state, metrics);
    let center = build_center_cluster(state, metrics);
    let right = build_right_cluster(state, metrics);

    let content_row = Row::new()
        .spacing(metrics.cluster_gap)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .push(left)
        .push(center)
        .push(right);

    let pill = container(content_row)
        .width(Length::Fill)
        .height(Length::Fixed(PLAYER_DOCK_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: metrics.pad_right,
            bottom: 0.0,
            left: metrics.pad_left,
        })
        .align_y(Vertical::Center)
        .style(move |_theme: &Theme| dock_pill_style(palette));

    opaque(pill)
}

/// Renders the floating velvet glass volume pill above the bottom-right dock
/// corner when `state.volume_popover_open` is active on narrow (`< 1040px`)
/// viewports, paired with a full-window transparent backdrop that dismisses it
/// on click.
pub fn volume_popover<'a>(state: &'a UiState) -> Option<Element<'a, UiMessage>> {
    let vw = effective_viewport_w(state.viewport_w);
    if !state.volume_popover_open || vw >= VOLUME_INLINE_BREAKPOINT {
        return None;
    }

    let palette = state.palette;
    let effective_vol = effective_volume(state);
    let vol_pct = volume_percent(effective_vol);

    let mute_btn = icon_button(
        volume_icon(effective_vol, state.player.muted, 18.0),
        34.0,
        false,
        palette,
        Some(UiMessage::ToggleMute),
    );

    let slider_box = container(volume_slider(effective_vol, palette, false))
        .width(Length::Fixed(POPOVER_SLIDER_WIDTH))
        .align_y(Vertical::Center);

    let pct_label = container(
        text(format!("{vol_pct}%"))
            .size(12.0)
            .color(palette.ink2)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(POPOVER_PCT_WIDTH))
    .align_x(Horizontal::Right)
    .align_y(Vertical::Center);

    let pill_row = Row::new()
        .spacing(8.0)
        .align_y(Vertical::Center)
        .push(mute_btn)
        .push(slider_box)
        .push(pct_label);

    let pill = container(pill_row)
        .padding(Padding::from([12.0_f32, 16.0_f32]))
        .style(move |_theme: &Theme| popover_pill_style(palette));

    let backdrop = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
        .on_press(UiMessage::ToggleVolumePopover)
        .on_right_press(UiMessage::ToggleVolumePopover)
        .interaction(mouse::Interaction::Idle);

    let right_inset = if vw < ULTRA_COMPACT_BREAKPOINT {
        16.0
    } else {
        20.0
    };
    let anchored_pill = container(opaque(pill))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Bottom)
        .padding(Padding {
            top: 16.0,
            right: right_inset,
            bottom: PLAYER_DOCK_HEIGHT + 28.0,
            left: 16.0,
        });

    Some(
        stack![backdrop, anchored_pill]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Left Cluster (`now`)
// ---------------------------------------------------------------------------

fn build_left_cluster<'a>(state: &'a UiState, metrics: DockMetrics) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let cover_size = if metrics.ultra_compact {
        COMPACT_COVER_SIZE
    } else {
        COVER_SIZE
    };
    let inner_gap = if metrics.ultra_compact { 10.0 } else { 14.0 };
    let btn_size = metrics.btn_size;

    let actions_w = btn_size
        + if metrics.show_add_playlist {
            btn_size + 2.0
        } else {
            0.0
        }
        + inner_gap;
    let text_budget = (metrics.left_slot_w - cover_size - inner_gap - actions_w).max(48.0);

    let left_content: Element<'a, UiMessage> = match state.player.track.as_ref() {
        Some(track) => {
            let art_key = track_cover_key(track, state.player.is_local, &state.images);
            let art_widget = cover(
                art_key,
                cover_size,
                COVER_RADIUS,
                false,
                &state.images,
                palette,
            );
            let grow_icon_size = if metrics.ultra_compact { 18.0 } else { 20.0 };
            let grow_overlay = container(icons::maximize(grow_icon_size, Color::WHITE))
                .center(Length::Fill)
                .style(|_theme: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.50))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: COVER_RADIUS.into(),
                    },
                    ..container::Style::default()
                });

            let cover_btn = button(hover(art_widget, grow_overlay))
                .width(Length::Fixed(cover_size))
                .height(Length::Fixed(cover_size))
                .padding(Padding::ZERO)
                .style(cover_button_style(palette))
                .on_press(UiMessage::OpenStage(true));

            let meta = build_track_metadata(track, state.player.is_local, text_budget, palette);

            let is_liked = state.effective_like(&track.id, track.like_status) == LikeStatus::Like;
            let heart_btn = icon_button(
                dock_icon(lc::icon_heart(), 20.0),
                btn_size,
                is_liked,
                palette,
                Some(UiMessage::ToggleLikeCurrent),
            );

            let mut actions = Row::new()
                .spacing(2.0)
                .align_y(Vertical::Center)
                .push(heart_btn);

            if metrics.show_add_playlist {
                let add_btn = icon_button(
                    dock_icon(lc::icon_circle_plus(), 20.0),
                    btn_size,
                    false,
                    palette,
                    Some(UiMessage::OpenAddToPlaylistModal {
                        video_id: track.id.clone(),
                        title: track.title.clone(),
                    }),
                );
                actions = actions.push(add_btn);
            }

            Row::new()
                .spacing(inner_gap)
                .align_y(Vertical::Center)
                .width(Length::Fill)
                .clip(true)
                .push(cover_btn)
                .push(meta)
                .push(actions)
                .into()
        }
        None => {
            let empty_sleeve = container(icons::music(22.0, palette.ink3))
                .center_x(Length::Fixed(cover_size))
                .center_y(Length::Fixed(cover_size))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: COVER_RADIUS.into(),
                    },
                    ..container::Style::default()
                });

            let idle_copy =
                ellipsize_for_width("Pick something to play", text_budget + actions_w, 13.0);

            Row::new()
                .spacing(inner_gap)
                .align_y(Vertical::Center)
                .width(Length::Fill)
                .clip(true)
                .push(empty_sleeve)
                .push(
                    container(
                        text(idle_copy)
                            .size(13.0)
                            .line_height(1.25_f32)
                            .color(palette.ink2)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    )
                    .width(Length::Fill)
                    .align_y(Vertical::Center)
                    .clip(true),
                )
                .into()
        }
    };

    container(left_content)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
}

fn build_track_metadata<'a>(
    track: &'a Track,
    is_local: bool,
    text_budget: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let title_budget = if is_local {
        (text_budget - 23.0).max(28.0)
    } else {
        (text_budget - 4.0).max(28.0)
    };
    let title_label = ellipsize_for_width(&track.title, title_budget, 15.8);

    let mut title_row = Row::new().spacing(5.0).align_y(Vertical::Center).clip(true);

    if is_local {
        title_row = title_row.push(icons::circle_arrow_down(14.0, palette.accent));
    }

    title_row = title_row.push(
        text(title_label)
            .size(15.0)
            .font(theme::FONT_BOLD)
            .line_height(1.25_f32)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    );

    let title_action = track
        .album
        .as_ref()
        .and_then(|album| album.browse.clone())
        .map_or(UiMessage::OpenStage(true), UiMessage::OpenBrowse);

    let title_btn = button(title_row)
        .padding(Padding::ZERO)
        .on_press(title_action)
        .style(title_link_button_style(palette));

    let has_named_artists = track.artists.iter().any(|a| !a.text.trim().is_empty());
    let has_author = !track.author.trim().is_empty();

    let mut col = Column::new()
        .spacing(1.0)
        .max_width(text_budget)
        .clip(true)
        .push(title_btn);

    if has_named_artists || has_author {
        let artists_el = build_artist_subtitle(track, has_named_artists, text_budget, palette);
        col = col.push(container(artists_el).align_y(Vertical::Center).clip(true));
    }

    col.into()
}

fn build_artist_subtitle<'a>(
    track: &'a Track,
    has_named_artists: bool,
    budget_px: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let fallback_browse = || {
        track
            .channel_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| BrowseTarget {
                id: id.to_owned(),
                params: None,
                kind: Some(ItemKind::Artist),
            })
    };

    if has_named_artists {
        let mut artists_row = Row::new().spacing(0.0).align_y(Vertical::Center);
        let mut remaining = budget_px.max(24.0);
        let sep_w = estimate_text_width(", ", 13.0);
        let mut rendered = 0usize;

        for artist in &track.artists {
            let clean = artist.text.trim();
            if clean.is_empty() {
                continue;
            }

            if rendered > 0 {
                if remaining < sep_w + 18.0 {
                    artists_row = artists_row.push(
                        text("…")
                            .size(13.0)
                            .line_height(1.25_f32)
                            .color(palette.ink2)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    );
                    break;
                }
                artists_row = artists_row.push(
                    text(", ")
                        .size(13.0)
                        .line_height(1.25_f32)
                        .color(palette.ink2)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                );
                remaining -= sep_w;
            }

            let target = artist.browse.clone().or_else(|| {
                if rendered == 0 {
                    fallback_browse()
                } else {
                    None
                }
            });

            let est_w = estimate_text_width(clean, 13.0);
            let truncated = est_w > remaining;
            let label = if truncated {
                ellipsize_for_width(clean, remaining, 13.0)
            } else {
                Cow::Borrowed(clean)
            };

            artists_row = artists_row.push(artist_link_element(label, target, palette));
            rendered += 1;

            if truncated {
                break;
            }
            remaining -= est_w;
        }

        return artists_row.into();
    }

    let label = ellipsize_for_width(track.author.trim(), budget_px, 13.0);
    artist_link_element(label, fallback_browse(), palette)
}

fn artist_link_element<'a>(
    label: Cow<'a, str>,
    target: Option<BrowseTarget>,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if let Some(browse) = target {
        button(
            text(label)
                .size(13.0)
                .line_height(1.25_f32)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .padding(Padding::ZERO)
        .style(inline_link_button_style(palette))
        .on_press(UiMessage::OpenBrowse(browse))
        .into()
    } else {
        text(label)
            .size(13.0)
            .line_height(1.25_f32)
            .color(palette.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None)
            .into()
    }
}

// ---------------------------------------------------------------------------
// Center Cluster (`centre`)
// ---------------------------------------------------------------------------

fn build_center_cluster<'a>(state: &'a UiState, metrics: DockMetrics) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let has_track = state.player.track.is_some();
    let transport_gap = if metrics.ultra_compact { 4.0 } else { 8.0 };
    let transport_btn_size = if metrics.ultra_compact { 34.0 } else { 36.0 };
    let skip_color = if has_track {
        palette.ink
    } else {
        palette.ink.scale_alpha(0.32)
    };

    let shuffle_active = state.player.shuffle;
    let shuffle_btn = icon_button(
        dock_icon(lc::icon_shuffle(), 18.0),
        transport_btn_size,
        shuffle_active,
        palette,
        has_track.then_some(UiMessage::ToggleShuffle),
    );

    let prev_btn = icon_button(
        controls::solid_skip_prev_glyph(20.0, skip_color),
        transport_btn_size,
        false,
        palette,
        has_track.then_some(UiMessage::PreviousTrack),
    );

    let play_btn = container(dock_play_button(
        state.is_playing(),
        PLAY_DISC_DIAMETER,
        palette,
        has_track.then_some(UiMessage::TogglePlayPause),
    ))
    .padding(Padding::from([0.0_f32, 4.0_f32]));

    let next_btn = icon_button(
        controls::solid_skip_next_glyph(20.0, skip_color),
        transport_btn_size,
        false,
        palette,
        has_track.then_some(UiMessage::NextTrack),
    );

    let repeat_active = state.player.repeat != RepeatMode::None;
    let repeat_icon = if state.player.repeat == RepeatMode::One {
        dock_icon(lc::icon_repeat_1(), 18.0)
    } else {
        dock_icon(lc::icon_repeat(), 18.0)
    };
    let repeat_btn = icon_button(
        repeat_icon,
        transport_btn_size,
        repeat_active,
        palette,
        has_track.then_some(UiMessage::CycleRepeat),
    );

    let mut transport_row = Row::new()
        .spacing(transport_gap)
        .align_y(Vertical::Center)
        .height(Length::Fixed(PLAY_DISC_DIAMETER));

    if !metrics.ultra_compact {
        transport_row = transport_row.push(shuffle_btn);
    }
    transport_row = transport_row.push(prev_btn).push(play_btn).push(next_btn);
    if !metrics.ultra_compact {
        transport_row = transport_row.push(repeat_btn);
    }

    let position_secs = state.effective_position();
    let duration_secs = state.player.duration_secs;
    let is_live = state.player.track.as_ref().is_some_and(|t| t.is_live);
    let scrub_disabled =
        !has_track || is_live || !duration_secs.is_finite() || duration_secs <= 0.0;
    let previewing = state.scrub_preview_secs.is_some() && has_track && !is_live;

    let elapsed_str = if has_track {
        clock(position_secs)
    } else {
        String::new()
    };
    let elapsed_color = if previewing {
        palette.ink
    } else {
        palette.ink2
    };
    let elapsed_width = if elapsed_str.len() > 5 {
        Length::Shrink
    } else {
        Length::Fixed(CLOCK_LABEL_WIDTH)
    };

    let elapsed_label = container(
        text(elapsed_str)
            .size(12.0)
            .color(elapsed_color)
            .wrapping(text::Wrapping::None),
    )
    .width(elapsed_width)
    .align_x(Horizontal::Right)
    .align_y(Vertical::Center);

    let scrubber = seek_bar(
        SeekBarProps {
            position_secs: if is_live { 0.0 } else { position_secs },
            duration_secs: if is_live { 0.0 } else { duration_secs },
            disabled: scrub_disabled,
            loop_a: if is_live { None } else { state.sound.loop_a },
            loop_b: if is_live { None } else { state.sound.loop_b },
            show_hover_time: !is_live,
            height: SEEK_BAR_HEIGHT,
            palette,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    );

    let duration_label = if is_live {
        container(
            text("LIVE")
                .size(11.5)
                .font(theme::FONT_BOLD)
                .color(palette.danger)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fixed(CLOCK_LABEL_WIDTH))
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
    } else {
        let duration_str = if has_track {
            clock(duration_secs)
        } else {
            String::new()
        };
        let duration_width = if duration_str.len() > 5 {
            Length::Shrink
        } else {
            Length::Fixed(CLOCK_LABEL_WIDTH)
        };
        container(
            text(duration_str)
                .size(12.0)
                .color(palette.ink2)
                .wrapping(text::Wrapping::None),
        )
        .width(duration_width)
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
    };

    let progress_gap = if metrics.ultra_compact { 6.0 } else { 10.0 };
    let scrubber_row = Row::new()
        .spacing(progress_gap)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(SEEK_BAR_HEIGHT))
        .push(elapsed_label)
        .push(scrubber)
        .push(duration_label);

    let center_col = Column::new()
        .spacing(1.0)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .max_width(CENTER_CLUSTER_MAX_WIDTH)
        .push(transport_row)
        .push(scrubber_row);

    let slot_width = metrics.center_w.map_or(Length::Fill, Length::Fixed);
    container(center_col)
        .width(slot_width)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

// ---------------------------------------------------------------------------
// Right Cluster (`tools`)
// ---------------------------------------------------------------------------

fn build_right_cluster<'a>(state: &'a UiState, metrics: DockMetrics) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let btn_size = metrics.btn_size;
    let icon_size = 18.0;
    let has_track = state.player.track.is_some();

    let lyrics_active =
        state.config.appearance.panel_open && state.config.appearance.panel_tab == PanelTab::Lyrics;
    let lyrics_msg = if lyrics_active {
        UiMessage::ToggleSidePanel
    } else {
        UiMessage::SelectPanelTab(PanelTab::Lyrics)
    };
    let lyrics_btn = icon_button(
        dock_icon(lc::icon_mic_2(), icon_size),
        btn_size,
        lyrics_active,
        palette,
        Some(lyrics_msg),
    );

    let queue_active =
        state.config.appearance.panel_open && state.config.appearance.panel_tab == PanelTab::Queue;
    let queue_msg = if queue_active {
        UiMessage::ToggleSidePanel
    } else {
        UiMessage::SelectPanelTab(PanelTab::Queue)
    };
    let queue_btn = icon_button(
        dock_icon(lc::icon_list_music(), icon_size),
        btn_size,
        queue_active,
        palette,
        Some(queue_msg),
    );

    let side_panel_active = state.config.appearance.panel_open
        && matches!(
            state.config.appearance.panel_tab,
            PanelTab::Playing | PanelTab::Related
        );
    let side_panel_msg = if side_panel_active {
        UiMessage::ToggleSidePanel
    } else {
        UiMessage::SelectPanelTab(PanelTab::Playing)
    };
    let side_panel_btn = icon_button(
        dock_icon(lc::icon_panel_right(), icon_size),
        btn_size,
        side_panel_active,
        palette,
        Some(side_panel_msg),
    );

    let sound_active = is_sound_button_active(state);
    let speed_modified = is_speed_modified(state);
    let sleeping = state.sound.sleep_label.is_some() || state.sound.sleep_end_of_track;
    let sound_btn: Element<'a, UiMessage> = if speed_modified {
        button(
            container(
                text(format_speed_tag(state.config.sound.speed))
                    .size(12.0)
                    .font(theme::FONT_BOLD)
                    .color(palette.accent)
                    .wrapping(text::Wrapping::None),
            )
            .center_y(Length::Fill),
        )
        .height(Length::Fixed(btn_size))
        .padding(Padding::from([0.0_f32, 9.0_f32]))
        .on_press(UiMessage::ToggleSoundPanel)
        .style(borderless_pill_style(palette))
        .into()
    } else if sleeping {
        icon_button(
            dock_icon(lc::icon_moon(), icon_size),
            btn_size,
            true,
            palette,
            Some(UiMessage::ToggleSoundPanel),
        )
    } else {
        icon_button(
            dock_icon(lc::icon_sliders_horizontal(), icon_size),
            btn_size,
            sound_active,
            palette,
            Some(UiMessage::ToggleSoundPanel),
        )
    };

    let effective_vol = effective_volume(state);
    let volume_control: Element<'a, UiMessage> = if metrics.inline_volume {
        let mute_btn = icon_button(
            volume_icon(effective_vol, state.player.muted, icon_size),
            btn_size,
            false,
            palette,
            Some(UiMessage::ToggleMute),
        );

        let slider_outer_w = metrics.volume_slider_w + VOLUME_TRACK_INSET * 2.0 + 2.0;
        let slider_box = container(volume_slider(effective_vol, palette, true))
            .width(Length::Fixed(slider_outer_w))
            .padding(Padding {
                top: 0.0,
                right: 2.0,
                bottom: 0.0,
                left: 0.0,
            })
            .align_y(Vertical::Center);

        Row::new()
            .spacing(0.0)
            .align_y(Vertical::Center)
            .push(mute_btn)
            .push(slider_box)
            .into()
    } else {
        let popover_open = state.volume_popover_open;
        icon_button(
            volume_icon(effective_vol, state.player.muted, icon_size),
            btn_size,
            popover_open,
            palette,
            Some(UiMessage::ToggleVolumePopover),
        )
    };

    let stage_active = state.stage.open;
    let stage_btn = icon_button(
        dock_icon(lc::icon_maximize_2(), icon_size),
        btn_size,
        stage_active,
        palette,
        has_track.then_some(UiMessage::OpenStage(true)),
    );

    let mut utility_row = Row::new().spacing(2.0).align_y(Vertical::Center);

    if metrics.show_extra_tools {
        utility_row = utility_row.push(lyrics_btn);
    }
    utility_row = utility_row.push(queue_btn);
    if metrics.show_extra_tools {
        utility_row = utility_row.push(side_panel_btn);
    }
    utility_row = utility_row
        .push(sound_btn)
        .push(volume_control)
        .push(stage_btn);

    let width = if metrics.ultra_compact {
        Length::Shrink
    } else {
        Length::Fill
    };

    container(utility_row)
        .width(width)
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
}

// ---------------------------------------------------------------------------
// Hover-Knob Volume Slider (matching `Slider.vue`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct VolumeSliderState {
    dragging: bool,
    drag_value: f32,
    hovered: bool,
}

#[derive(Debug, Clone, Copy)]
struct VolumeSlider {
    value: f32,
    palette: Palette,
    show_tip: bool,
}

fn volume_slider<'a>(value: f32, palette: Palette, show_tip: bool) -> Element<'a, UiMessage> {
    let safe_value = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    };

    canvas(VolumeSlider {
        value: safe_value,
        palette,
        show_tip,
    })
    .width(Length::Fill)
    .height(Length::Fixed(VOLUME_SLIDER_HEIGHT))
    .into()
}

impl canvas::Program<UiMessage> for VolumeSlider {
    type State = VolumeSliderState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<UiMessage>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_over(bounds) {
                    let next = volume_x_to_ratio(pos.x, bounds);
                    state.dragging = true;
                    state.drag_value = next;
                    state.hovered = true;
                    return Some(canvas::Action::publish(UiMessage::SetVolume(next)).and_capture());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state.dragging {
                    let pos = cursor.land().position().unwrap_or(*position);
                    let next = volume_x_to_ratio(pos.x, bounds);
                    state.drag_value = next;
                    state.hovered = cursor.is_over(bounds);
                    return Some(canvas::Action::publish(UiMessage::SetVolume(next)).and_capture());
                }

                let over = cursor.is_over(bounds);
                if over != state.hovered {
                    state.hovered = over;
                    return Some(canvas::Action::request_redraw());
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    state.dragging = false;
                    state.hovered = cursor.is_over(bounds);
                    return Some(canvas::Action::publish(UiMessage::CommitVolume).and_capture());
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if !state.dragging && state.hovered {
                    state.hovered = false;
                    return Some(canvas::Action::request_redraw());
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.is_over(bounds) {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. }
                        | mouse::ScrollDelta::Pixels { y, .. } => *y,
                    };
                    if dy.abs() > f32::EPSILON {
                        let step = if dy > 0.0 { 0.05 } else { -0.05 };
                        let base = if state.dragging {
                            state.drag_value
                        } else {
                            self.value
                        };
                        let next = (base + step).clamp(0.0, 1.0);
                        state.drag_value = next;
                        return Some(
                            canvas::Action::publish(UiMessage::SetVolume(next)).and_capture(),
                        );
                    }
                }
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    let next = volume_x_to_ratio(position.x, bounds);
                    state.dragging = true;
                    state.drag_value = next;
                    state.hovered = true;
                    return Some(canvas::Action::publish(UiMessage::SetVolume(next)).and_capture());
                }
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                if state.dragging {
                    let next = volume_x_to_ratio(position.x, bounds);
                    state.drag_value = next;
                    return Some(canvas::Action::publish(UiMessage::SetVolume(next)).and_capture());
                }
            }
            Event::Touch(touch::Event::FingerLifted { .. }) => {
                if state.dragging {
                    state.dragging = false;
                    state.hovered = false;
                    return Some(canvas::Action::publish(UiMessage::CommitVolume).and_capture());
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) if state.dragging => {
                state.dragging = false;
                state.hovered = false;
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
        let p = self.palette;
        let dragging = state.dragging;
        let hovered = state.hovered || cursor.is_over(bounds);
        let active_visual = hovered || dragging;

        let (track_left, track_width) = volume_track_span(bounds.width);
        let track_h: f32 = if active_visual { 6.0 } else { 4.0 };
        let track_cy = bounds.height * 0.5;
        let track_y = track_cy - track_h * 0.5;
        let track_radius = border::Radius::from(track_h * 0.5);

        let ratio = if dragging {
            state.drag_value
        } else {
            self.value
        }
        .clamp(0.0, 1.0);
        let knob_x = track_left + ratio * track_width;

        let hover_tip = if self.show_tip && active_visual {
            let label = format!("{}%", volume_percent(ratio));
            let pill_w = (label.len() as f32 * 6.8 + 14.0).max(36.0);
            let pill_h = 20.0;
            let max_x = (bounds.width - pill_w).max(0.0);
            let pill_x = (knob_x - pill_w * 0.5).clamp(0.0, max_x);
            let pill_y = track_cy - 10.5 - pill_h;
            Some((
                label,
                Rectangle {
                    x: pill_x,
                    y: pill_y,
                    width: pill_w,
                    height: pill_h,
                },
            ))
        } else {
            None
        };

        let top_clip = hover_tip
            .as_ref()
            .map_or(0.0, |(_, rect)| (rect.y - 4.0).min(0.0));
        let clip_bounds = Rectangle {
            x: 0.0,
            y: top_clip,
            width: bounds.width,
            height: bounds.height - top_clip,
        };

        let mut frame = canvas::Frame::with_bounds(renderer, clip_bounds);

        // 1. Unfilled track rail (`ink @ 0.20` rest, `0.22` active).
        if track_width > 0.5 {
            let bg_path = canvas::Path::rounded_rectangle(
                Point::new(track_left, track_y),
                Size::new(track_width, track_h),
                track_radius,
            );
            frame.fill(
                &bg_path,
                p.ink.scale_alpha(if active_visual { 0.22 } else { 0.20 }),
            );
        }

        // 2. Filled track (`ink` at rest, `accent` on hover/drag).
        let fill_w = (knob_x - track_left).max(0.0);
        if fill_w > 0.5 {
            let fill_path = canvas::Path::rounded_rectangle(
                Point::new(track_left, track_y),
                Size::new(fill_w, track_h),
                track_radius,
            );
            frame.fill(&fill_path, if active_visual { p.accent } else { p.ink });
        }

        // 3. Hover/drag-only circular knob (strictly hidden at rest).
        if active_visual {
            let max_r = (bounds.height * 0.5 - 1.0).max(3.0);
            let thumb_r = 6.5_f32.min(max_r);
            let center = Point::new(knob_x, track_cy);

            let outer_shadow =
                canvas::Path::circle(Point::new(center.x, center.y + 1.5), thumb_r + 1.25);
            frame.fill(
                &outer_shadow,
                Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.20 } else { 0.12 }),
            );

            let inner_shadow =
                canvas::Path::circle(Point::new(center.x, center.y + 1.0), thumb_r + 0.5);
            frame.fill(
                &inner_shadow,
                Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.36 } else { 0.22 }),
            );

            let knob = canvas::Path::circle(center, thumb_r);
            frame.fill(&knob, p.ink);
        }

        // 4. Floating percentage tooltip pill above the hovered/dragged knob.
        if let Some((label, pill)) = hover_tip {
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
                font: theme::FONT_SEMIBOLD,
                align_x: text::Alignment::Center,
                align_y: Vertical::Center,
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
        if state.dragging {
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

fn volume_track_span(width: f32) -> (f32, f32) {
    let inset = (width * 0.25).clamp(0.0, VOLUME_TRACK_INSET);
    let track_width = (width - 2.0 * inset).max(1.0);
    (inset, track_width)
}

fn volume_x_to_ratio(point_x: f32, bounds: Rectangle) -> f32 {
    let (track_left, track_width) = volume_track_span(bounds.width);
    let local_x = point_x - bounds.x;
    ((local_x - track_left) / track_width).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// Helpers & Styles
// ---------------------------------------------------------------------------

#[inline]
fn dock_icon<'a>(icon: iced::widget::Text<'a, Theme>, size: f32) -> Element<'a, UiMessage> {
    icon.size(size).into()
}

#[inline]
fn tool_button_size(viewport_w: f32) -> f32 {
    if viewport_w >= WIDE_DOCK_BREAKPOINT {
        36.0
    } else if viewport_w >= ULTRA_COMPACT_BREAKPOINT {
        34.0
    } else {
        32.0
    }
}

#[inline]
fn effective_viewport_w(raw: f32) -> f32 {
    if raw.is_finite() && raw > 0.0 {
        raw
    } else {
        DEFAULT_VIEWPORT_W
    }
}

#[inline]
fn effective_volume(state: &UiState) -> f32 {
    if state.player.muted {
        0.0
    } else if state.player.volume.is_finite() {
        state.player.volume.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn volume_percent(effective_vol: f32) -> u8 {
    let clamped = if effective_vol.is_finite() {
        effective_vol.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (clamped * 100.0).round() as u8
}

fn volume_icon<'a>(effective_vol: f32, muted: bool, size: f32) -> Element<'a, UiMessage> {
    if muted {
        dock_icon(lc::icon_volume_x(), size)
    } else if effective_vol <= 0.001 {
        dock_icon(lc::icon_volume(), size)
    } else if effective_vol < 0.5 {
        dock_icon(lc::icon_volume_1(), size)
    } else {
        dock_icon(lc::icon_volume_2(), size)
    }
}

fn is_speed_modified(state: &UiState) -> bool {
    state.config.sound.speed.is_finite() && (state.config.sound.speed - 1.0).abs() > 0.01
}

fn format_speed_tag(speed: f32) -> String {
    let safe = if speed.is_finite() && speed > 0.0 {
        speed
    } else {
        1.0
    };
    let rounded = (safe * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}×")
}

fn is_sound_button_active(state: &UiState) -> bool {
    state.sound.open
        || state.config.sound.equaliser
        || state.config.sound.even_loudness
        || is_speed_modified(state)
        || state.sound.sleep_label.is_some()
        || state.sound.sleep_end_of_track
        || state.sound.loop_a.is_some()
        || state.sound.loop_b.is_some()
}

fn track_cover_key<'a>(track: &'a Track, is_local: bool, images: &ImageCache) -> Option<&'a str> {
    let local_key = track
        .local_cover_path
        .as_deref()
        .filter(|path| !path.is_empty());

    if let Some(key) = local_key
        && (is_local || images.get(key).is_some())
    {
        return Some(key);
    }

    best_thumbnail(&track.thumbnails, 160).or(local_key)
}

fn char_advance(ch: char, font_size: f32) -> f32 {
    match ch {
        'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | ' ' | '·' => font_size * 0.32,
        'm' | 'w' | 'M' | 'W' | '@' | '%' => font_size * 0.82,
        c if is_wide_glyph(c) => font_size * 1.0,
        c if c.is_ascii_uppercase() => font_size * 0.64,
        _ => font_size * 0.54,
    }
}

fn estimate_text_width(input: &str, font_size: f32) -> f32 {
    input.chars().map(|ch| char_advance(ch, font_size)).sum()
}

fn ellipsize_for_width<'a>(input: &'a str, max_width_px: f32, font_size: f32) -> Cow<'a, str> {
    let trimmed = input.trim();
    if trimmed.is_empty() || !max_width_px.is_finite() || max_width_px <= 0.0 || font_size <= 0.0 {
        return Cow::Borrowed(trimmed);
    }

    if estimate_text_width(trimmed, font_size) <= max_width_px {
        return Cow::Borrowed(trimmed);
    }

    let ellipsis_px = font_size * 0.72;
    let budget = (max_width_px - ellipsis_px).max(0.0);
    let mut used = 0.0_f32;
    let mut end_byte = 0usize;

    for (idx, ch) in trimmed.char_indices() {
        let w = char_advance(ch, font_size);
        if used + w > budget && end_byte > 0 {
            break;
        }
        used += w;
        end_byte = idx + ch.len_utf8();
        if used >= budget {
            break;
        }
    }

    let prefix = trimmed[..end_byte].trim_end();
    if prefix.is_empty() {
        Cow::Borrowed("…")
    } else {
        let mut out = String::with_capacity(prefix.len() + 3);
        out.push_str(prefix);
        out.push('…');
        Cow::Owned(out)
    }
}

fn is_wide_glyph(ch: char) -> bool {
    let cp = ch as u32;
    (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0x9FFF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE10..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0x1F300..=0x1FAFF).contains(&cp)
}

/// Opaque artwork-tinted velvet surface preventing sharp un-blurred scrolling
/// text from bleeding through the dock while pairing a crisp 1px specular glass
/// rim with a deep floating shadow matching `tokens.css` (`.glass`, `--rim`, `--shadow-float`).
fn velvet_glass_bg(palette: Palette) -> Color {
    if palette.dark {
        let t = 0.25_f32;
        Color::from_rgba(
            palette.ground.r + (palette.raise.r - palette.ground.r) * t,
            palette.ground.g + (palette.raise.g - palette.ground.g) * t,
            palette.ground.b + (palette.raise.b - palette.ground.b) * t,
            1.0,
        )
    } else {
        Color::from_rgba(palette.ground.r, palette.ground.g, palette.ground.b, 1.0)
    }
}

fn velvet_glass_style(palette: Palette, radius: f32) -> container::Style {
    let bg = velvet_glass_bg(palette);
    let rim = if palette.dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.07)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.05)
    };
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.55 } else { 0.20 }),
        offset: Vector::new(0.0, 18.0),
        blur_radius: 50.0,
    };

    container::Style {
        text_color: Some(palette.ink),
        background: Some(Background::Color(bg)),
        border: Border {
            color: rim,
            width: 1.0,
            radius: radius.into(),
        },
        shadow,
        ..container::Style::default()
    }
}

fn dock_pill_style(palette: Palette) -> container::Style {
    velvet_glass_style(palette, DOCK_RADIUS)
}

fn cover_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, _status| button::Style {
        background: None,
        text_color: palette.ink,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: COVER_RADIUS.into(),
        },
        ..button::Style::default()
    }
}

fn title_link_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 4.0.into(),
        };

        match status {
            button::Status::Active | button::Status::Hovered => button::Style {
                background: None,
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: None,
                text_color: palette.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn inline_link_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 4.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: None,
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: None,
                text_color: palette.accent,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn borderless_pill_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 18.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.accent,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: palette.accent,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: palette.accent,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.accent.scale_alpha(0.32),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn popover_pill_style(palette: Palette) -> container::Style {
    velvet_glass_style(palette, POPOVER_RADIUS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use iced::event;
    use ytmusic_core::{Link, PlaybackState, Thumbnail, VideoType};

    fn sample_track() -> Track {
        Track {
            id: "vid123".to_owned(),
            title: "Midnight Telemetry (Extended Mix)".to_owned(),
            author: "Signal Drift".to_owned(),
            artists: vec![
                Link {
                    text: "Signal Drift".to_owned(),
                    browse: Some(BrowseTarget {
                        id: "UCartist1".to_owned(),
                        params: None,
                        kind: Some(ItemKind::Artist),
                    }),
                },
                Link {
                    text: "Amber Waves".to_owned(),
                    browse: None,
                },
            ],
            album: Some(Link {
                text: "Nocturne".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_nocturne".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            channel_id: Some("UCartist1".to_owned()),
            duration_seconds: 245,
            thumbnails: vec![
                Thumbnail {
                    url: "https://example.invalid/small.jpg".to_owned(),
                    width: 60,
                    height: 60,
                },
                Thumbnail {
                    url: "https://example.invalid/med.jpg".to_owned(),
                    width: 226,
                    height: 226,
                },
            ],
            like_status: LikeStatus::Like,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: Some("/music/vid123.opus".to_owned()),
            local_cover_path: Some("/music/vid123.jpg".to_owned()),
            playlist_id: None,
        }
    }

    #[test]
    fn dock_height_and_pill_style_match_contract() {
        assert_eq!(PLAYER_DOCK_HEIGHT, 80.0);

        let dark = Palette::build(Seed::DEFAULT, true);
        let dark_style = dock_pill_style(dark);
        assert_eq!(dark_style.border.width, 1.0);
        assert_eq!(
            dark_style.border.color,
            Color::from_rgba(1.0, 1.0, 1.0, 0.07)
        );
        assert_eq!(dark_style.border.radius.top_left, DOCK_RADIUS);
        assert_eq!(
            dark_style.background,
            Some(Background::Color(velvet_glass_bg(dark)))
        );
        assert_eq!(velvet_glass_bg(dark).a, 1.0);
        assert_eq!(
            dark_style.shadow.color,
            Color::from_rgba(0.0, 0.0, 0.0, 0.55)
        );
        assert_eq!(dark_style.shadow.offset, Vector::new(0.0, 18.0));
        assert_eq!(dark_style.shadow.blur_radius, 50.0);

        let light = Palette::build(Seed::DEFAULT, false);
        let light_style = dock_pill_style(light);
        assert_eq!(light_style.border.width, 1.0);
        assert_eq!(
            light_style.border.color,
            Color::from_rgba(0.0, 0.0, 0.0, 0.05)
        );
        assert_eq!(light_style.border.radius.top_left, DOCK_RADIUS);
        assert_eq!(
            light_style.background,
            Some(Background::Color(velvet_glass_bg(light)))
        );
        assert_eq!(velvet_glass_bg(light).a, 1.0);
        assert_eq!(
            light_style.shadow.color,
            Color::from_rgba(0.0, 0.0, 0.0, 0.20)
        );
        assert_eq!(light_style.shadow.offset, Vector::new(0.0, 18.0));
        assert_eq!(light_style.shadow.blur_radius, 50.0);

        let dark_pop = popover_pill_style(dark);
        assert_eq!(dark_pop.background, dark_style.background);
        assert_eq!(dark_pop.border.color, dark_style.border.color);
        assert_eq!(dark_pop.border.radius.top_left, POPOVER_RADIUS);
        assert_eq!(dark_pop.shadow, dark_style.shadow);

        let light_pop = popover_pill_style(light);
        assert_eq!(light_pop.background, light_style.background);
        assert_eq!(light_pop.border.color, light_style.border.color);
        assert_eq!(light_pop.border.radius.top_left, POPOVER_RADIUS);
        assert_eq!(light_pop.shadow, light_style.shadow);
    }

    #[test]
    fn dock_metrics_match_electron_grid_and_prevent_clipping() {
        let wide = DockMetrics::for_viewport(1920.0, false);
        assert_eq!(wide.center_w, Some(640.0));
        assert_eq!(wide.cluster_gap, 24.0);
        assert_eq!(wide.pad_left, 10.0);
        assert_eq!(wide.pad_right, 14.0);
        assert_eq!(wide.volume_slider_w, 104.0);

        let default_w = DockMetrics::for_viewport(1380.0, false);
        assert!((default_w.center_w.expect("desktop center") - 1380.0 * 0.44).abs() < 1e-3);
        assert!(default_w.volume_slider_w >= VOLUME_SLIDER_MIN_WIDTH);
        assert!(
            default_w.inline_volume && default_w.show_extra_tools && default_w.show_add_playlist
        );

        // Narrow inline breakpoints must still fit all 6 tools + >=60px slider cleanly.
        for speed_mod in [false, true] {
            for vw in [1040.0, 1080.0, 1160.0, 1280.0] {
                let m = DockMetrics::for_viewport(vw, speed_mod);
                assert!(m.inline_volume);
                assert!(m.volume_slider_w >= VOLUME_SLIDER_MIN_WIDTH);
                assert!(m.center_w.expect("inline center") >= CENTER_CLUSTER_MIN_WIDTH);
            }
        }

        let medium = DockMetrics::for_viewport(960.0, false);
        assert!(!medium.inline_volume);
        assert!(!medium.ultra_compact);
        assert_eq!(medium.cluster_gap, 16.0);
        assert!((medium.center_w.expect("medium center") - 960.0 * 0.38).abs() < 1e-3);

        let compact = DockMetrics::for_viewport(720.0, false);
        assert!(compact.ultra_compact);
        assert_eq!(compact.center_w, None);
        assert_eq!(compact.cluster_gap, 10.0);
        assert_eq!(compact.pad_right, 10.0);
    }

    #[test]
    fn volume_slider_click_drag_wheel_and_commit_flow() {
        let slider = VolumeSlider {
            value: 0.5,
            palette: Palette::default(),
            show_tip: true,
        };
        let mut state = VolumeSliderState::default();
        let bounds = Rectangle {
            x: 10.0,
            y: 30.0,
            width: 113.0, // 6.5px inset each side => exact 100.0px track
            height: VOLUME_SLIDER_HEIGHT,
        };

        // Click at 25% (x = 10 + 6.5 + 25 = 41.5)
        let press_pt = Point::new(41.5, 40.0);
        let action = <VolumeSlider as canvas::Program<UiMessage>>::update(
            &slider,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(press_pt),
        )
        .expect("press should publish SetVolume");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        assert!(state.dragging);
        match msg {
            Some(UiMessage::SetVolume(v)) => assert!((v - 0.25).abs() < 1e-3, "got {v}"),
            other => panic!("expected SetVolume(0.25), got {other:?}"),
        }

        // Drag to 80% (x = 10 + 6.5 + 80 = 96.5)
        let drag_pt = Point::new(96.5, 10.0);
        let action = <VolumeSlider as canvas::Program<UiMessage>>::update(
            &slider,
            &mut state,
            &Event::Mouse(mouse::Event::CursorMoved { position: drag_pt }),
            bounds,
            mouse::Cursor::Available(drag_pt),
        )
        .expect("drag should publish SetVolume");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        match msg {
            Some(UiMessage::SetVolume(v)) => assert!((v - 0.80).abs() < 1e-3, "got {v}"),
            other => panic!("expected SetVolume(0.80), got {other:?}"),
        }

        // Release commits volume and clears drag state
        let action = <VolumeSlider as canvas::Program<UiMessage>>::update(
            &slider,
            &mut state,
            &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(drag_pt),
        )
        .expect("release should publish CommitVolume");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        assert!(!state.dragging);
        assert!(matches!(msg, Some(UiMessage::CommitVolume)));

        // Wheel scroll up steps +5% from current value (0.50 -> 0.55)
        let hover_pt = Point::new(50.0, 40.0);
        let action = <VolumeSlider as canvas::Program<UiMessage>>::update(
            &slider,
            &mut state,
            &Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
            }),
            bounds,
            mouse::Cursor::Available(hover_pt),
        )
        .expect("wheel up should publish SetVolume");
        let (msg, _, status) = action.into_inner();
        assert_eq!(status, event::Status::Captured);
        match msg {
            Some(UiMessage::SetVolume(v)) => assert!((v - 0.55).abs() < 1e-3, "got {v}"),
            other => panic!("expected SetVolume(0.55), got {other:?}"),
        }
    }

    #[test]
    fn effective_volume_and_percentage_handle_mute_and_bounds() {
        let mut state = UiState::default();
        state.player.volume = 0.72;
        state.player.muted = false;
        assert!((effective_volume(&state) - 0.72).abs() < 1e-6);
        assert_eq!(volume_percent(effective_volume(&state)), 72);

        state.player.muted = true;
        assert_eq!(effective_volume(&state), 0.0);
        assert_eq!(volume_percent(effective_volume(&state)), 0);

        state.player.muted = false;
        state.player.volume = 1.5;
        assert_eq!(effective_volume(&state), 1.0);
        assert_eq!(volume_percent(effective_volume(&state)), 100);

        state.player.volume = f32::NAN;
        assert_eq!(effective_volume(&state), 0.0);
    }

    #[test]
    fn speed_tag_formats_cleanly() {
        assert_eq!(format_speed_tag(1.25), "1.25×");
        assert_eq!(format_speed_tag(1.5), "1.5×");
        assert_eq!(format_speed_tag(2.0), "2×");
        assert_eq!(format_speed_tag(0.75), "0.75×");
    }

    #[test]
    fn track_cover_key_prefers_local_cover_when_local_else_best_thumbnail() {
        let track = sample_track();
        let cache = ImageCache::new();

        assert_eq!(
            track_cover_key(&track, true, &cache),
            Some("/music/vid123.jpg")
        );
        assert_eq!(
            track_cover_key(&track, false, &cache),
            Some("https://example.invalid/med.jpg")
        );

        let mut no_local = track.clone();
        no_local.local_cover_path = None;
        assert_eq!(
            track_cover_key(&no_local, true, &cache),
            Some("https://example.invalid/med.jpg")
        );
    }

    #[test]
    fn sound_button_active_reflects_any_sound_feature() {
        let mut state = UiState::default();
        assert!(!is_sound_button_active(&state));

        state.sound.open = true;
        assert!(is_sound_button_active(&state));
        state.sound.open = false;

        state.config.sound.equaliser = true;
        assert!(is_sound_button_active(&state));
        state.config.sound.equaliser = false;

        state.config.sound.even_loudness = true;
        assert!(is_sound_button_active(&state));
        state.config.sound.even_loudness = false;

        state.config.sound.speed = 1.005;
        assert!(!is_sound_button_active(&state));
        state.config.sound.speed = 1.25;
        assert!(is_sound_button_active(&state));
        state.config.sound.speed = 1.0;

        state.sound.sleep_label = Some("15m".to_owned());
        assert!(is_sound_button_active(&state));
        state.sound.sleep_label = None;

        state.sound.loop_a = Some(10.0);
        state.sound.loop_b = Some(40.0);
        assert!(is_sound_button_active(&state));
    }

    #[test]
    fn volume_popover_shows_only_when_open_and_narrow() {
        let mut state = UiState::default();
        state.player.volume = 0.65;

        state.viewport_w = 960.0;
        state.volume_popover_open = false;
        assert!(volume_popover(&state).is_none());

        state.volume_popover_open = true;
        assert!(volume_popover(&state).is_some());

        state.viewport_w = 1039.0;
        assert!(volume_popover(&state).is_some());

        state.viewport_w = 1040.0;
        assert!(volume_popover(&state).is_none());

        state.viewport_w = 1380.0;
        assert!(volume_popover(&state).is_none());
    }

    #[test]
    fn player_dock_builds_across_viewports_themes_and_states() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };

            // Idle dock across breakpoints
            for width in [720.0, 820.0, 960.0, 1039.0, 1040.0, 1440.0] {
                state.viewport_w = width;
                let _el = player_dock(&state);
            }

            // Active playback with local cover, loop markers, repeat one, and lyrics tab
            state.player.track = Some(sample_track());
            state.player.state = PlaybackState::Playing;
            state.player.position_secs = 74.0;
            state.player.duration_secs = 245.0;
            state.player.volume = 0.4;
            state.player.shuffle = true;
            state.player.repeat = RepeatMode::One;
            state.player.is_local = true;
            state.sound.loop_a = Some(30.0);
            state.sound.loop_b = Some(120.0);
            state.config.appearance.panel_open = true;
            state.config.appearance.panel_tab = PanelTab::Lyrics;
            state.volume_popover_open = true;

            for width in [720.0, 820.0, 960.0, 1039.0, 1040.0, 1440.0] {
                state.viewport_w = width;
                let _dock = player_dock(&state);
                let _pop = volume_popover(&state);
            }

            // Scrub preview highlight branch
            state.scrub_preview_secs = Some(120.0);
            let _ = player_dock(&state);
            state.scrub_preview_secs = None;

            // Live stream branch (bold red LIVE badge, disabled SeekBar)
            let mut live_track = sample_track();
            live_track.is_live = true;
            state.player.track = Some(live_track);
            let _ = player_dock(&state);
            state.player.track = Some(sample_track());

            // Speed tag & sleep timer branches
            state.config.sound.speed = 1.25;
            let _ = player_dock(&state);
            state.config.sound.speed = 1.0;
            state.sound.sleep_label = Some("15m".to_owned());
            let _ = player_dock(&state);
        }
    }

    #[test]
    fn ellipsize_handles_ascii_and_unicode_cleanly() {
        assert_eq!(ellipsize_for_width("Short", 160.0, 15.0), "Short");
        let clipped = ellipsize_for_width(
            "An Exceptionally Long Song Title That Must Truncate Cleanly",
            110.0,
            15.0,
        );
        assert!(clipped.ends_with('…'));

        let cjk = "東京の夜の静かな街並みとネオンライトの反射";
        let clipped_cjk = ellipsize_for_width(cjk, 90.0, 15.0);
        assert!(clipped_cjk.ends_with('…'));
    }
}

//! Bottom Player Dock and responsive narrow-viewport Volume Popover for `ytmusic-ui`.
//!
//! Renders the persistent frosted-glass playback bar anchored at the bottom of
//! the main shell with three balanced regions (`FillPortion(3)` /
//! `FillPortion(5)` / `FillPortion(3)`):
//!
//! - **Left Track Cluster**: 52×52 artwork trigger for Fullscreen Stage,
//!   single-line truncated bold title, clickable artist links, downloaded
//!   indicator badge, and compact Like / Dislike controls (automatically hidden
//!   below `820px`).
//! - **Center Transport & Scrubber Cluster**: Shuffle, Previous, optically
//!   centered 38px circular Play/Pause disc, Next, Repeat, and a precision
//!   canvas seek bar flanked by fixed-width tabular timestamps.
//! - **Right Utility Cluster**: Sound / EQ, Lyrics, Queue / Side Panel, inline
//!   volume control (`>= 1040px`) or popover trigger (`< 1040px`), Miniplayer
//!   PiP toggle, and Fullscreen Stage expand trigger.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, button, container, mouse_area, opaque, rule, space, stack, text};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Shadow, Theme, Vector,
    font, mouse,
};
use ytmusic_core::{
    BrowseTarget, ItemKind, LikeStatus, PanelTab, RepeatMode, Track, best_thumbnail, clock,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{Palette, glass_card_style};
use crate::widgets::controls::{
    SeekBarProps, icon_button, play_disc_button, seek_bar, styled_slider,
};
use crate::widgets::media::cover;

/// Fixed height of the bottom player dock in logical pixels.
pub const PLAYER_DOCK_HEIGHT: f32 = 82.0;

const FEEDBACK_BREAKPOINT: f32 = 820.0;
const VOLUME_INLINE_BREAKPOINT: f32 = 1040.0;
const DEFAULT_VIEWPORT_W: f32 = 1380.0;

const COVER_SIZE: f32 = 52.0;
const COVER_RADIUS: f32 = 8.0;
const PLAY_DISC_DIAMETER: f32 = 38.0;
const CLOCK_LABEL_WIDTH: f32 = 44.0;
const SEEK_BAR_HEIGHT: f32 = 18.0;

const LEFT_CLUSTER_MAX_WIDTH: f32 = 380.0;
const LEFT_INNER_GAP: f32 = 10.0;
const FEEDBACK_BUTTON_SIZE: f32 = 28.0;
const CENTER_CLUSTER_MAX_WIDTH: f32 = 640.0;

const POPOVER_SLIDER_WIDTH: f32 = 132.0;
const POPOVER_PCT_WIDTH: f32 = 36.0;

const BOLD_FONT: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

/// Renders the fixed-height (`82px`) frosted-glass bottom player dock with a
/// crisp 1px top hairline border and balanced left, center, and right clusters.
pub fn player_dock<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let vw = effective_viewport_w(state.viewport_w);
    let compact = vw < FEEDBACK_BREAKPOINT;
    let pad_x = if compact { 12.0 } else { 16.0 };
    let cluster_gap = if compact { 10.0 } else { 12.0 };
    let usable_w = (vw - pad_x * 2.0 - cluster_gap * 2.0).max(320.0);

    let left = build_left_cluster(state, vw, usable_w);
    let center = build_center_cluster(state, compact);
    let right = build_right_cluster(state, vw, usable_w);

    let content_row = Row::new()
        .spacing(cluster_gap)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .push(left)
        .push(center)
        .push(right);

    let top_hairline = rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
        color: palette.border,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    });

    let dock_column = Column::new()
        .width(Length::Fill)
        .height(Length::Fixed(PLAYER_DOCK_HEIGHT))
        .push(top_hairline)
        .push(
            container(content_row)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding::from([0.0, pad_x]))
                .align_y(Vertical::Center),
        );

    container(dock_column)
        .width(Length::Fill)
        .height(Length::Fixed(PLAYER_DOCK_HEIGHT))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(palette.ink),
            background: Some(Background::Color(palette.glass)),
            ..container::Style::default()
        })
        .into()
}

/// Renders the floating glass volume pill above the bottom-right dock corner
/// when `state.volume_popover_open` is active on narrow (`< 1040px`) viewports,
/// paired with a full-window transparent backdrop that dismisses it on click.
pub fn volume_popover<'a>(state: &'a UiState) -> Option<Element<'a, UiMessage>> {
    let vw = effective_viewport_w(state.viewport_w);
    if !state.volume_popover_open || vw >= VOLUME_INLINE_BREAKPOINT {
        return None;
    }

    let palette = state.palette;
    let effective_vol = effective_volume(state);
    let vol_pct = volume_percent(effective_vol);

    let mute_icon_color = if state.player.muted || effective_vol <= 0.001 {
        palette.ink3
    } else {
        palette.ink2
    };
    let mute_btn = icon_button(
        volume_icon(effective_vol, state.player.muted, 16.0, mute_icon_color).into(),
        30.0,
        false,
        palette,
        Some(UiMessage::ToggleMute),
    );

    let slider_box = container(styled_slider(
        0.0..=1.0,
        effective_vol,
        0.01,
        false,
        palette,
        UiMessage::SetVolume,
        Some(UiMessage::CommitVolume),
    ))
    .width(Length::Fixed(POPOVER_SLIDER_WIDTH))
    .align_y(Vertical::Center);

    let pct_label = container(
        text(format!("{vol_pct}%"))
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(palette.ink2)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(POPOVER_PCT_WIDTH))
    .align_x(Horizontal::Right)
    .align_y(Vertical::Center);

    let pill_row = Row::new()
        .spacing(10.0)
        .align_y(Vertical::Center)
        .push(mute_btn)
        .push(slider_box)
        .push(pct_label);

    let pill = container(pill_row)
        .padding(Padding::from([8.0, 14.0]))
        .style(move |_theme: &Theme| popover_pill_style(palette));

    let backdrop = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
        .on_press(UiMessage::ToggleVolumePopover)
        .on_right_press(UiMessage::ToggleVolumePopover)
        .interaction(mouse::Interaction::Idle);

    let right_inset = if vw < FEEDBACK_BREAKPOINT { 14.0 } else { 20.0 };
    let anchored_pill = container(opaque(pill))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Bottom)
        .padding(Padding {
            top: 16.0,
            right: right_inset,
            bottom: PLAYER_DOCK_HEIGHT + 10.0,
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
// Cluster Builders
// ---------------------------------------------------------------------------

fn build_left_cluster<'a>(
    state: &'a UiState,
    viewport_w: f32,
    usable_w: f32,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let show_feedback = viewport_w >= FEEDBACK_BREAKPOINT;
    let left_slot_w = (usable_w * 3.0 / 11.0).min(LEFT_CLUSTER_MAX_WIDTH);
    let feedback_w = if show_feedback {
        FEEDBACK_BUTTON_SIZE * 2.0 + 2.0 + LEFT_INNER_GAP
    } else {
        0.0
    };
    let text_budget = (left_slot_w - COVER_SIZE - LEFT_INNER_GAP - feedback_w).max(48.0);

    let (cover_art, meta_col, feedback_row) = match state.player.track.as_ref() {
        Some(track) => {
            let art_key = track_cover_key(track, state.player.is_local, &state.images);
            let art_widget = cover(
                art_key,
                COVER_SIZE,
                COVER_RADIUS,
                false,
                &state.images,
                palette,
            );
            let cover_btn = button(art_widget)
                .width(Length::Fixed(COVER_SIZE))
                .height(Length::Fixed(COVER_SIZE))
                .padding(Padding::ZERO)
                .style(cover_button_style(palette))
                .on_press(UiMessage::OpenStage(true));

            let is_downloaded = state.player.is_local || state.is_track_downloaded(&track.id);
            let meta = build_track_metadata(track, is_downloaded, text_budget, palette);

            let like_status = state.effective_like(&track.id, track.like_status);
            let is_liked = like_status == LikeStatus::Like;
            let is_disliked = like_status == LikeStatus::Dislike;

            let feedback = show_feedback.then(|| {
                let like_color = if is_liked {
                    palette.accent
                } else {
                    palette.ink2
                };
                let dislike_color = if is_disliked {
                    palette.accent
                } else {
                    palette.ink2
                };

                let like_btn = icon_button(
                    icons::thumbs_up(14.5, like_color).into(),
                    FEEDBACK_BUTTON_SIZE,
                    is_liked,
                    palette,
                    Some(UiMessage::ToggleLikeCurrent),
                );
                let dislike_btn = icon_button(
                    icons::thumbs_down(14.5, dislike_color).into(),
                    FEEDBACK_BUTTON_SIZE,
                    is_disliked,
                    palette,
                    Some(UiMessage::ToggleDislikeCurrent),
                );

                Row::new()
                    .spacing(2.0)
                    .align_y(Vertical::Center)
                    .push(like_btn)
                    .push(dislike_btn)
            });

            (cover_btn.into(), meta, feedback)
        }
        None => {
            let art_placeholder = cover(
                None,
                COVER_SIZE,
                COVER_RADIUS,
                false,
                &state.images,
                palette,
            );

            let idle_title = ellipsize_for_width("Nothing playing", text_budget, 13.5);
            let idle_sub = ellipsize_for_width("Pick a track to listen", text_budget, 12.0);
            let meta = Column::new()
                .spacing(2.0)
                .width(Length::Fill)
                .clip(true)
                .push(
                    container(
                        text(idle_title)
                            .size(13.5)
                            .font(BOLD_FONT)
                            .line_height(1.2)
                            .color(palette.ink2)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    )
                    .width(Length::Fill)
                    .align_y(Vertical::Center)
                    .clip(true),
                )
                .push(
                    container(
                        text(idle_sub)
                            .size(12.0)
                            .line_height(1.2)
                            .color(palette.ink3)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    )
                    .width(Length::Fill)
                    .align_y(Vertical::Center)
                    .clip(true),
                )
                .into();

            let feedback = show_feedback.then(|| {
                let disabled_color = palette.ink3.scale_alpha(0.42);
                Row::new()
                    .spacing(2.0)
                    .align_y(Vertical::Center)
                    .push(icon_button(
                        icons::thumbs_up(14.5, disabled_color).into(),
                        FEEDBACK_BUTTON_SIZE,
                        false,
                        palette,
                        None,
                    ))
                    .push(icon_button(
                        icons::thumbs_down(14.5, disabled_color).into(),
                        FEEDBACK_BUTTON_SIZE,
                        false,
                        palette,
                        None,
                    ))
            });

            (art_placeholder, meta, feedback)
        }
    };

    let mut left_row = Row::new()
        .spacing(LEFT_INNER_GAP)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .clip(true)
        .push(cover_art)
        .push(meta_col);

    if let Some(feedback) = feedback_row {
        left_row = left_row.push(feedback);
    }

    let bounded = container(left_row)
        .width(Length::Fill)
        .max_width(LEFT_CLUSTER_MAX_WIDTH)
        .align_y(Vertical::Center)
        .clip(true);

    container(bounded)
        .width(Length::FillPortion(3))
        .height(Length::Fill)
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
}

fn build_track_metadata<'a>(
    track: &'a Track,
    is_downloaded: bool,
    text_budget: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let has_named_artists = track.artists.iter().any(|a| !a.text.trim().is_empty());
    let has_author = !track.author.trim().is_empty();
    let has_subtitle = has_named_artists || has_author;

    let title_budget = if !has_subtitle && is_downloaded {
        (text_budget - 18.0).max(24.0)
    } else {
        text_budget
    };
    let title_label = ellipsize_for_width(&track.title, title_budget, 13.5);
    let title_text = text(title_label)
        .size(13.5)
        .font(BOLD_FONT)
        .line_height(1.2)
        .color(palette.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    let mut title_row = Row::new()
        .spacing(5.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .clip(true)
        .push(
            container(title_text)
                .width(Length::Fill)
                .align_y(Vertical::Center)
                .clip(true),
        );

    if !has_subtitle && is_downloaded {
        title_row = title_row.push(downloaded_indicator(palette));
    }

    let mut col = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .clip(true)
        .push(title_row);

    if has_subtitle {
        let mut sub_row = Row::new()
            .spacing(5.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .clip(true);

        let sub_budget = if is_downloaded {
            sub_row = sub_row.push(downloaded_indicator(palette));
            (text_budget - 18.0).max(24.0)
        } else {
            text_budget
        };

        let artists_el = build_artist_subtitle(track, has_named_artists, sub_budget, palette);
        sub_row = sub_row.push(
            container(artists_el)
                .width(Length::Fill)
                .align_y(Vertical::Center)
                .clip(true),
        );

        col = col.push(sub_row);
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
        let sep_w = estimate_text_width(", ", 12.0);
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
                            .size(12.0)
                            .line_height(1.2)
                            .color(palette.ink2)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    );
                    break;
                }
                artists_row = artists_row.push(
                    text(", ")
                        .size(12.0)
                        .line_height(1.2)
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

            let est_w = estimate_text_width(clean, 12.0);
            let truncated = est_w > remaining;
            let label = if truncated {
                ellipsize_for_width(clean, remaining, 12.0)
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

    let label = ellipsize_for_width(track.author.trim(), budget_px, 12.0);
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
                .size(12.0)
                .line_height(1.2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .padding(Padding::ZERO)
        .style(inline_link_button_style(palette))
        .on_press(UiMessage::OpenBrowse(browse))
        .into()
    } else {
        text(label)
            .size(12.0)
            .line_height(1.2)
            .color(palette.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None)
            .into()
    }
}

fn downloaded_indicator<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(icons::circle_arrow_down(12.5, palette.success))
        .align_y(Vertical::Center)
        .into()
}

fn build_center_cluster<'a>(state: &'a UiState, compact: bool) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let transport_gap = if compact { 8.0 } else { 10.0 };

    let shuffle_active = state.player.shuffle;
    let shuffle_color = if shuffle_active {
        palette.accent
    } else {
        palette.ink2
    };
    let shuffle_btn = icon_button(
        icons::shuffle(15.0, shuffle_color).into(),
        30.0,
        shuffle_active,
        palette,
        Some(UiMessage::ToggleShuffle),
    );

    let prev_btn = icon_button(
        icons::skip_back(16.0, palette.ink).into(),
        32.0,
        false,
        palette,
        Some(UiMessage::PreviousTrack),
    );

    let play_btn = play_disc_button(
        state.is_playing(),
        PLAY_DISC_DIAMETER,
        palette,
        Some(UiMessage::TogglePlayPause),
    );

    let next_btn = icon_button(
        icons::skip_forward(16.0, palette.ink).into(),
        32.0,
        false,
        palette,
        Some(UiMessage::NextTrack),
    );

    let repeat_active = state.player.repeat != RepeatMode::None;
    let repeat_color = if repeat_active {
        palette.accent
    } else {
        palette.ink2
    };
    let repeat_icon = if state.player.repeat == RepeatMode::One {
        icons::repeat_one(15.0, repeat_color)
    } else {
        icons::repeat(15.0, repeat_color)
    };
    let repeat_btn = icon_button(
        repeat_icon.into(),
        30.0,
        repeat_active,
        palette,
        Some(UiMessage::CycleRepeat),
    );

    let transport_row = Row::new()
        .spacing(transport_gap)
        .align_y(Vertical::Center)
        .height(Length::Fixed(PLAY_DISC_DIAMETER))
        .push(shuffle_btn)
        .push(prev_btn)
        .push(play_btn)
        .push(next_btn)
        .push(repeat_btn);

    let position_secs = state.effective_position();
    let duration_secs = state.player.duration_secs;
    let scrub_disabled =
        state.player.track.is_none() || !duration_secs.is_finite() || duration_secs <= 0.0;

    let elapsed_label = container(
        text(clock(position_secs))
            .size(11.0)
            .font(Font::MONOSPACE)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(CLOCK_LABEL_WIDTH))
    .align_x(Horizontal::Right)
    .align_y(Vertical::Center);

    let scrubber = seek_bar(
        SeekBarProps {
            position_secs,
            duration_secs,
            disabled: scrub_disabled,
            loop_a: state.sound.loop_a,
            loop_b: state.sound.loop_b,
            show_hover_time: true,
            height: SEEK_BAR_HEIGHT,
            palette,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    );

    let duration_label = container(
        text(clock(duration_secs))
            .size(11.0)
            .font(Font::MONOSPACE)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(CLOCK_LABEL_WIDTH))
    .align_x(Horizontal::Left)
    .align_y(Vertical::Center);

    let scrubber_row = Row::new()
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(SEEK_BAR_HEIGHT))
        .push(elapsed_label)
        .push(scrubber)
        .push(duration_label);

    let center_col = Column::new()
        .spacing(4.0)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .max_width(CENTER_CLUSTER_MAX_WIDTH)
        .push(transport_row)
        .push(scrubber_row);

    container(center_col)
        .width(Length::FillPortion(5))
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

fn build_right_cluster<'a>(
    state: &'a UiState,
    viewport_w: f32,
    usable_w: f32,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let inline_volume = viewport_w >= VOLUME_INLINE_BREAKPOINT;
    let compact = viewport_w < FEEDBACK_BREAKPOINT;
    let btn_size = if compact { 28.0 } else { 30.0 };
    let icon_size = if compact { 14.5 } else { 15.5 };
    let group_gap = if compact { 2.0 } else { 3.0 };

    let sound_active = is_sound_button_active(state);
    let sound_btn = icon_button(
        icons::sliders(
            icon_size,
            if sound_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        btn_size,
        sound_active,
        palette,
        Some(UiMessage::ToggleSoundPanel),
    );

    let lyrics_active =
        state.config.appearance.panel_open && state.config.appearance.panel_tab == PanelTab::Lyrics;
    let lyrics_btn = icon_button(
        icons::lyrics(
            icon_size,
            if lyrics_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        btn_size,
        lyrics_active,
        palette,
        Some(UiMessage::SelectPanelTab(PanelTab::Lyrics)),
    );

    let panel_active = state.config.appearance.panel_open;
    let panel_btn = icon_button(
        icons::panel_right(
            icon_size,
            if panel_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        btn_size,
        panel_active,
        palette,
        Some(UiMessage::ToggleSidePanel),
    );

    let effective_vol = effective_volume(state);
    let volume_control: Element<'a, UiMessage> = if inline_volume {
        let right_slot_w = usable_w * 3.0 / 11.0;
        let slider_w = (right_slot_w - 202.0).clamp(64.0, 96.0);
        let mute_icon_color = if state.player.muted || effective_vol <= 0.001 {
            palette.ink3
        } else {
            palette.ink2
        };

        let mute_btn = icon_button(
            volume_icon(
                effective_vol,
                state.player.muted,
                icon_size,
                mute_icon_color,
            )
            .into(),
            btn_size,
            false,
            palette,
            Some(UiMessage::ToggleMute),
        );

        let slider_box = container(styled_slider(
            0.0..=1.0,
            effective_vol,
            0.01,
            false,
            palette,
            UiMessage::SetVolume,
            Some(UiMessage::CommitVolume),
        ))
        .width(Length::Fixed(slider_w))
        .align_y(Vertical::Center);

        Row::new()
            .spacing(4.0)
            .align_y(Vertical::Center)
            .push(mute_btn)
            .push(slider_box)
            .into()
    } else {
        let popover_open = state.volume_popover_open;
        let trigger_color = if popover_open {
            palette.accent
        } else if state.player.muted || effective_vol <= 0.001 {
            palette.ink3
        } else {
            palette.ink2
        };

        icon_button(
            volume_icon(effective_vol, state.player.muted, icon_size, trigger_color).into(),
            btn_size,
            popover_open,
            palette,
            Some(UiMessage::ToggleVolumePopover),
        )
    };

    let pip_active = state.miniplayer_open;
    let pip_btn = icon_button(
        icons::pip(
            icon_size,
            if pip_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        btn_size,
        pip_active,
        palette,
        Some(UiMessage::ToggleMiniplayer),
    );

    let stage_active = state.stage.open;
    let stage_btn = icon_button(
        icons::maximize(
            icon_size,
            if stage_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        btn_size,
        stage_active,
        palette,
        Some(UiMessage::OpenStage(true)),
    );

    let utility_row = Row::new()
        .spacing(group_gap)
        .align_y(Vertical::Center)
        .push(sound_btn)
        .push(lyrics_btn)
        .push(panel_btn)
        .push(volume_control)
        .push(pip_btn)
        .push(stage_btn);

    container(utility_row)
        .width(Length::FillPortion(3))
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
}

// ---------------------------------------------------------------------------
// Helpers & Styles
// ---------------------------------------------------------------------------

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

fn volume_icon<'a>(
    effective_vol: f32,
    muted: bool,
    size: f32,
    color: Color,
) -> iced::widget::Text<'a, Theme> {
    if muted || effective_vol <= 0.001 {
        icons::volume_mute(size, color)
    } else if effective_vol < 0.5 {
        icons::volume_low(size, color)
    } else {
        icons::volume_high(size, color)
    }
}

fn is_sound_button_active(state: &UiState) -> bool {
    let speed_modified =
        state.config.sound.speed.is_finite() && (state.config.sound.speed - 1.0).abs() > 0.01;
    state.sound.open
        || state.config.sound.equaliser
        || state.config.sound.even_loudness
        || speed_modified
        || state.sound.sleep_label.is_some()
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

fn cover_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.42 } else { 0.20 }),
        offset: Vector::new(0.0, 3.0),
        blur_radius: 12.0,
    };

    move |_theme, status| {
        let base_border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: COVER_RADIUS.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.ink,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: None,
                text_color: palette.ink,
                border: Border {
                    color: palette.border_strong,
                    width: 1.0,
                    radius: COVER_RADIUS.into(),
                },
                shadow: hover_shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: None,
                text_color: palette.ink,
                border: Border {
                    color: palette.accent.scale_alpha(0.65),
                    width: 1.0,
                    radius: COVER_RADIUS.into(),
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3,
                border: base_border,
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

fn popover_pill_style(palette: Palette) -> container::Style {
    let base = glass_card_style(palette, 999.0);
    let shadow = if palette.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.48),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.16),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        }
    };

    container::Style {
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow,
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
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
            album: None,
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
    fn dock_height_matches_contract() {
        assert_eq!(PLAYER_DOCK_HEIGHT, 82.0);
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
            for width in [720.0, 820.0, 1039.0, 1040.0, 1440.0] {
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
            state.miniplayer_open = true;
            state.volume_popover_open = true;

            for width in [720.0, 820.0, 1039.0, 1040.0, 1440.0] {
                state.viewport_w = width;
                let _dock = player_dock(&state);
                let _pop = volume_popover(&state);
            }
        }
    }

    #[test]
    fn ellipsize_handles_ascii_and_unicode_cleanly() {
        assert_eq!(ellipsize_for_width("Short", 160.0, 13.5), "Short");
        let clipped = ellipsize_for_width(
            "An Exceptionally Long Song Title That Must Truncate Cleanly",
            110.0,
            13.5,
        );
        assert!(clipped.ends_with('…'));

        let cjk = "東京の夜の静かな街並みとネオンライトの反射";
        let clipped_cjk = ellipsize_for_width(cjk, 90.0, 13.5);
        assert!(clipped_cjk.ends_with('…'));
    }
}

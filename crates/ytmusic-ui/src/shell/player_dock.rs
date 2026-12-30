//! Floating frosted-glass Player Dock and responsive narrow-viewport Volume
//! Popover for `ytmusic-ui`.
//!
//! Renders the signature detached `20px`-rounded frosted glass playback pill
//! (`80px` tall) with three balanced regions:
//!
//! - **Left (`now`)**: `60×60` rounded (`12px`) cover art with hover expand
//!   overlay (opens Stage), `15px` Bold clickable title with an inline accent
//!   download indicator when playing local files, `13px` clickable artist links,
//!   and borderless Heart + Add-to-playlist controls.
//! - **Center (`centre`)**: Borderless Shuffle, Previous, high-contrast `38px`
//!   circular [`dock_play_button`], Next, Repeat, and a sleek hover-knob seek
//!   bar flanked by `12px` tabular timestamps.
//! - **Right (`tools`)**: Borderless Lyrics, Queue, Side Panel toggle, Sound/EQ
//!   (accented with optional speed tag or sleep moon when active), Speaker mute
//!   with an inline `96px` volume slider (`>= 1040px`) or floating popover
//!   (`< 1040px`), and Fullscreen Stage trigger.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, button, container, hover, mouse_area, opaque, space, stack, text};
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
use crate::theme::Palette;
use crate::widgets::controls::{
    SeekBarProps, dock_play_button, icon_button, seek_bar, styled_slider,
};
use crate::widgets::media::cover;

/// Fixed height of the floating detached player dock pill in logical pixels.
pub const PLAYER_DOCK_HEIGHT: f32 = 80.0;

const ULTRA_COMPACT_BREAKPOINT: f32 = 760.0;
const EXTRA_TOOLS_BREAKPOINT: f32 = 860.0;
const ADD_PLAYLIST_BREAKPOINT: f32 = 960.0;
const VOLUME_INLINE_BREAKPOINT: f32 = 1040.0;
const WIDE_DOCK_BREAKPOINT: f32 = 1160.0;
const DEFAULT_VIEWPORT_W: f32 = 1380.0;

const COVER_SIZE: f32 = 60.0;
const COMPACT_COVER_SIZE: f32 = 46.0;
const COVER_RADIUS: f32 = 12.0;
const DOCK_RADIUS: f32 = 20.0;
const PLAY_DISC_DIAMETER: f32 = 38.0;
const CLOCK_LABEL_WIDTH: f32 = 40.0;
const SEEK_BAR_HEIGHT: f32 = 18.0;

const CENTER_CLUSTER_MAX_WIDTH: f32 = 640.0;
const POPOVER_SLIDER_WIDTH: f32 = 140.0;
const POPOVER_PCT_WIDTH: f32 = 38.0;

const BOLD_FONT: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

/// Renders the `80px`-tall floating `20px`-rounded frosted-glass player dock pill.
pub fn player_dock<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let vw = effective_viewport_w(state.viewport_w);
    let ultra_compact = vw < ULTRA_COMPACT_BREAKPOINT;

    let pad_left = 10.0;
    let pad_right = if ultra_compact { 10.0 } else { 14.0 };
    let cluster_gap = if ultra_compact {
        10.0
    } else if vw < VOLUME_INLINE_BREAKPOINT {
        16.0
    } else {
        24.0
    };
    let dock_w = (vw - 40.0).max(360.0);
    let usable_w = (dock_w - pad_left - pad_right - cluster_gap * 2.0).max(300.0);

    let left = build_left_cluster(state, vw, usable_w);
    let center = build_center_cluster(state, ultra_compact);
    let right = build_right_cluster(state, vw, usable_w);

    let content_row = Row::new()
        .spacing(cluster_gap)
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
            right: pad_right,
            bottom: 0.0,
            left: pad_left,
        })
        .align_y(Vertical::Center)
        .style(move |_theme: &Theme| dock_pill_style(palette));

    opaque(pill)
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
        volume_icon(effective_vol, state.player.muted, 18.0, mute_icon_color).into(),
        34.0,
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
            .size(12.0)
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
        .padding(Padding::from([10.0_f32, 14.0_f32]))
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

fn build_left_cluster<'a>(
    state: &'a UiState,
    viewport_w: f32,
    usable_w: f32,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let ultra_compact = viewport_w < ULTRA_COMPACT_BREAKPOINT;
    let show_add_playlist = viewport_w >= ADD_PLAYLIST_BREAKPOINT;
    let cover_size = if ultra_compact {
        COMPACT_COVER_SIZE
    } else {
        COVER_SIZE
    };
    let inner_gap = if ultra_compact { 10.0 } else { 14.0 };
    let btn_size = tool_button_size(viewport_w);

    let left_slot_w = if ultra_compact {
        (usable_w - 148.0).max(140.0) * 0.5
    } else {
        usable_w * 0.30
    };
    let actions_w = btn_size
        + if show_add_playlist {
            btn_size + 2.0
        } else {
            0.0
        }
        + inner_gap;
    let text_budget = (left_slot_w - cover_size - inner_gap - actions_w).max(56.0);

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
            let grow_icon_size = if ultra_compact { 18.0 } else { 20.0 };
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
            let heart_color = if is_liked {
                palette.accent
            } else {
                palette.ink2
            };
            let heart_btn = icon_button(
                icons::heart(20.0, heart_color).into(),
                btn_size,
                is_liked,
                palette,
                Some(UiMessage::ToggleLikeCurrent),
            );

            let mut actions = Row::new()
                .spacing(2.0)
                .align_y(Vertical::Center)
                .push(heart_btn);

            if show_add_playlist {
                let add_btn = icon_button(
                    icons::list_plus(20.0, palette.ink2).into(),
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
                            .line_height(1.2_f32)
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

    let portion = if ultra_compact { 4 } else { 3 };
    container(left_content)
        .width(Length::FillPortion(portion))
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
        (text_budget - 19.0).max(28.0)
    } else {
        text_budget
    };
    let title_label = ellipsize_for_width(&track.title, title_budget, 15.0);

    let mut title_row = Row::new()
        .spacing(5.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .clip(true);

    if is_local {
        title_row = title_row.push(icons::circle_arrow_down(14.0, palette.accent));
    }

    title_row = title_row.push(
        container(
            text(title_label)
                .size(15.0)
                .font(BOLD_FONT)
                .line_height(1.2_f32)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .clip(true),
    );

    let title_action = track
        .album
        .as_ref()
        .and_then(|album| album.browse.clone())
        .map_or(UiMessage::OpenStage(true), UiMessage::OpenBrowse);

    let title_btn = button(title_row)
        .width(Length::Fill)
        .padding(Padding::ZERO)
        .on_press(title_action)
        .style(title_link_button_style(palette));

    let has_named_artists = track.artists.iter().any(|a| !a.text.trim().is_empty());
    let has_author = !track.author.trim().is_empty();

    let mut col = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .clip(true)
        .push(title_btn);

    if has_named_artists || has_author {
        let artists_el = build_artist_subtitle(track, has_named_artists, text_budget, palette);
        col = col.push(
            container(artists_el)
                .width(Length::Fill)
                .align_y(Vertical::Center)
                .clip(true),
        );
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
                            .line_height(1.2_f32)
                            .color(palette.ink2)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    );
                    break;
                }
                artists_row = artists_row.push(
                    text(", ")
                        .size(13.0)
                        .line_height(1.2_f32)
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
                .line_height(1.2_f32)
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
            .line_height(1.2_f32)
            .color(palette.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None)
            .into()
    }
}

// ---------------------------------------------------------------------------
// Center Cluster (`centre`)
// ---------------------------------------------------------------------------

fn build_center_cluster<'a>(state: &'a UiState, ultra_compact: bool) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let has_track = state.player.track.is_some();
    let transport_gap = if ultra_compact { 4.0 } else { 8.0 };
    let transport_btn_size = 34.0;
    let disabled_ink = palette.ink3.scale_alpha(0.32);

    let shuffle_active = state.player.shuffle;
    let shuffle_color = if !has_track {
        disabled_ink
    } else if shuffle_active {
        palette.accent
    } else {
        palette.ink2
    };
    let shuffle_btn = icon_button(
        icons::shuffle(18.0, shuffle_color).into(),
        transport_btn_size,
        shuffle_active,
        palette,
        has_track.then_some(UiMessage::ToggleShuffle),
    );

    let prev_btn = icon_button(
        icons::skip_back(20.0, if has_track { palette.ink } else { disabled_ink }).into(),
        transport_btn_size,
        false,
        palette,
        has_track.then_some(UiMessage::PreviousTrack),
    );

    let play_btn = container(dock_play_button(
        state.is_playing(),
        PLAY_DISC_DIAMETER,
        palette,
        Some(UiMessage::TogglePlayPause),
    ))
    .padding(Padding::from([0.0_f32, 4.0_f32]));

    let next_btn = icon_button(
        icons::skip_forward(20.0, if has_track { palette.ink } else { disabled_ink }).into(),
        transport_btn_size,
        false,
        palette,
        has_track.then_some(UiMessage::NextTrack),
    );

    let repeat_active = state.player.repeat != RepeatMode::None;
    let repeat_color = if !has_track {
        disabled_ink
    } else if repeat_active {
        palette.accent
    } else {
        palette.ink2
    };
    let repeat_icon = if state.player.repeat == RepeatMode::One {
        icons::repeat_one(18.0, repeat_color)
    } else {
        icons::repeat(18.0, repeat_color)
    };
    let repeat_btn = icon_button(
        repeat_icon.into(),
        transport_btn_size,
        repeat_active,
        palette,
        has_track.then_some(UiMessage::CycleRepeat),
    );

    let mut transport_row = Row::new()
        .spacing(transport_gap)
        .align_y(Vertical::Center)
        .height(Length::Fixed(PLAY_DISC_DIAMETER));

    if !ultra_compact {
        transport_row = transport_row.push(shuffle_btn);
    }
    transport_row = transport_row.push(prev_btn).push(play_btn).push(next_btn);
    if !ultra_compact {
        transport_row = transport_row.push(repeat_btn);
    }

    let position_secs = state.effective_position();
    let duration_secs = state.player.duration_secs;
    let is_live = state.player.track.as_ref().is_some_and(|t| t.is_live);
    let scrub_disabled =
        !has_track || is_live || !duration_secs.is_finite() || duration_secs <= 0.0;

    let elapsed_str = if has_track {
        clock(position_secs)
    } else {
        "0:00".to_owned()
    };
    let time_color = if has_track {
        palette.ink2
    } else {
        palette.ink3
    };

    let elapsed_label = container(
        text(elapsed_str)
            .size(12.0)
            .color(time_color)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(CLOCK_LABEL_WIDTH))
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
                .font(BOLD_FONT)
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
            "0:00".to_owned()
        };
        container(
            text(duration_str)
                .size(12.0)
                .color(time_color)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fixed(CLOCK_LABEL_WIDTH))
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
    };

    let progress_gap = if ultra_compact { 6.0 } else { 10.0 };
    let scrubber_row = Row::new()
        .spacing(progress_gap)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(SEEK_BAR_HEIGHT))
        .push(elapsed_label)
        .push(scrubber)
        .push(duration_label);

    let center_col = Column::new()
        .spacing(2.0)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .max_width(CENTER_CLUSTER_MAX_WIDTH)
        .push(transport_row)
        .push(scrubber_row);

    container(center_col)
        .width(Length::FillPortion(4))
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

// ---------------------------------------------------------------------------
// Right Cluster (`tools`)
// ---------------------------------------------------------------------------

fn build_right_cluster<'a>(
    state: &'a UiState,
    viewport_w: f32,
    usable_w: f32,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let inline_volume = viewport_w >= VOLUME_INLINE_BREAKPOINT;
    let show_extra = viewport_w >= EXTRA_TOOLS_BREAKPOINT;
    let ultra_compact = viewport_w < ULTRA_COMPACT_BREAKPOINT;
    let btn_size = tool_button_size(viewport_w);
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
        icons::list_music(
            icon_size,
            if queue_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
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
        icons::panel_right(
            icon_size,
            if side_panel_active {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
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
                    .font(BOLD_FONT)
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
            icons::moon(icon_size, palette.accent).into(),
            btn_size,
            true,
            palette,
            Some(UiMessage::ToggleSoundPanel),
        )
    } else {
        icon_button(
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
        )
    };

    let effective_vol = effective_volume(state);
    let volume_control: Element<'a, UiMessage> = if inline_volume {
        let right_slot_w = usable_w * 0.30;
        let fixed_tools_w = btn_size * 6.0 + 30.0 + if speed_modified { 16.0 } else { 0.0 };
        let slider_w = (right_slot_w - fixed_tools_w).clamp(60.0, 96.0);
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
        .width(Length::Fixed(slider_w + 8.0))
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 2.0,
        })
        .align_y(Vertical::Center);

        Row::new()
            .spacing(2.0)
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

    let stage_active = state.stage.open;
    let stage_color = if !has_track {
        palette.ink3.scale_alpha(0.32)
    } else if stage_active {
        palette.accent
    } else {
        palette.ink2
    };
    let stage_btn = icon_button(
        icons::maximize(icon_size, stage_color).into(),
        btn_size,
        stage_active,
        palette,
        has_track.then_some(UiMessage::OpenStage(true)),
    );

    let mut utility_row = Row::new().spacing(2.0).align_y(Vertical::Center);

    if show_extra {
        utility_row = utility_row.push(lyrics_btn);
    }
    utility_row = utility_row.push(queue_btn);
    if show_extra {
        utility_row = utility_row.push(side_panel_btn);
    }
    utility_row = utility_row
        .push(sound_btn)
        .push(volume_control)
        .push(stage_btn);

    let width = if ultra_compact {
        Length::Shrink
    } else {
        Length::FillPortion(3)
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
// Helpers & Styles
// ---------------------------------------------------------------------------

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
        || (state.sound.loop_a.is_some() && state.sound.loop_b.is_some())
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

fn dock_pill_style(palette: Palette) -> container::Style {
    let bg = palette
        .raise
        .scale_alpha(if palette.dark { 0.97 } else { 0.98 });
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.56 } else { 0.22 }),
        offset: Vector::new(0.0, 14.0),
        blur_radius: 40.0,
    };

    container::Style {
        text_color: Some(palette.ink),
        background: Some(Background::Color(bg)),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: DOCK_RADIUS.into(),
        },
        shadow,
        ..container::Style::default()
    }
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
            radius: 999.0.into(),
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
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.48 } else { 0.20 }),
        offset: Vector::new(0.0, 14.0),
        blur_radius: 40.0,
    };

    container::Style {
        text_color: Some(palette.ink),
        background: Some(Background::Color(palette.raise)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow,
        ..container::Style::default()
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
        assert_eq!(dark_style.border.color, dark.border_strong);
        assert_eq!(
            dark_style.background,
            Some(Background::Color(dark.raise.scale_alpha(0.97)))
        );
        assert_eq!(dark_style.shadow.offset, Vector::new(0.0, 14.0));
        assert_eq!(dark_style.shadow.blur_radius, 40.0);

        let light = Palette::build(Seed::DEFAULT, false);
        let light_style = dock_pill_style(light);
        assert_eq!(
            light_style.background,
            Some(Background::Color(light.raise.scale_alpha(0.98)))
        );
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

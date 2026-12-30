//! Right-hand contextual side panel (`Playing`, `Queue`, `Lyrics`, `Related`)
//! and shared synced lyrics renderer for `ytmusic-ui`.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, image, row, rule, scrollable, space, text,
};
use iced::{
    Background, Border, Color, ContentFit, Element, Font, Length, Padding, Shadow, Theme, Vector,
    border, font,
};
use ytmusic_audio::VideoFrame;
use ytmusic_core::{
    BrowseTarget, Item, ItemKind, LikeStatus, Lyrics, PanelTab, QueueItem, Route, Section,
    SectionLayout, Track, VideoType, WatchEndpoint, active_line_index, best_thumbnail, clock,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::cards::{self, CardActions};
use crate::widgets::controls::icon_button;
use crate::widgets::media::{cover, empty_state, fit_title, playing_bars, skeleton_rows};

/// Stable scrollable widget ID for the side-panel Lyrics viewport so smooth
/// active-line auto-scroll can target it reliably.
pub const LYRICS_SCROLLABLE_ID: &str = "ytmusic-side-lyrics-scroll";

const PANEL_MIN_WIDTH: f32 = 290.0;
const PANEL_MAX_WIDTH: f32 = 440.0;
const PANEL_DEFAULT_WIDTH: f32 = 344.0;
const COVER_MAX_SIZE: f32 = 280.0;
const RELATED_CARD_WIDTH: f32 = 136.0;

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
    ..Font::MONOSPACE
};

// ---------------------------------------------------------------------------
// Public Entry Points
// ---------------------------------------------------------------------------

/// Renders the right-hand contextual side panel (`Playing`, `Queue`, `Lyrics`,
/// `Related`) with a crisp zero-jump segmented tab bar and close control.
pub fn side_panel<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let panel_width = clamp_panel_width(state.config.appearance.panel_width);
    let inner_width = (panel_width - 1.0).max(PANEL_MIN_WIDTH - 1.0);

    let header = panel_header(state.config.appearance.panel_tab, palette);

    let body: Element<'a, UiMessage> = match state.config.appearance.panel_tab {
        PanelTab::Playing => playing_tab(state, palette, inner_width),
        PanelTab::Queue => queue_tab(state, palette),
        PanelTab::Lyrics => lyrics_tab(state, palette),
        PanelTab::Related => related_tab(state, palette),
    };

    let content_col = column![
        header,
        horizontal_divider(palette),
        container(body).width(Length::Fill).height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .spacing(0.0);

    let panel_surface = container(content_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(palette.ink),
            background: Some(Background::Color(palette.glass)),
            ..container::Style::default()
        });

    let shell = row![vertical_divider(palette), panel_surface]
        .width(Length::Fixed(panel_width))
        .height(Length::Fill)
        .spacing(0.0);

    container(shell)
        .width(Length::Fixed(panel_width))
        .height(Length::Fill)
        .into()
}

/// Shared synced & plain lyrics viewport reused by both the Side Panel
/// (`large = false`, 16px bold) and Fullscreen Stage (`large = true`, 26px bold).
///
/// All styling derives strictly from the passed `palette` so callers such as
/// Stage can supply `Palette::forced_dark(...)`.
///
/// Active-line transitions change **only** text color (`palette.ink` vs
/// `palette.ink3`) while keeping font size, weight, line height, and padding
/// completely invariant — guaranteeing zero layout jitter or scale bounce.
pub fn lyrics_lines_view<'a>(
    state: &'a UiState,
    palette: Palette,
    large: bool,
    scroll_id: &'static str,
) -> Element<'a, UiMessage> {
    if state.player.track.is_none() {
        return empty_state(
            icons::lyrics(26.0, palette.ink3),
            "Nothing playing yet",
            "Start playing a song to follow along with its lyrics.",
            None,
            palette,
        );
    }

    if state.lyrics.loading {
        return lyrics_loading_skeleton(palette, large);
    }

    let Some(lyrics) = state.lyrics.lyrics.as_ref() else {
        return empty_state(
            icons::lyrics(26.0, palette.ink3),
            "No lyrics available for this track",
            "Lyrics weren't provided for this recording.",
            None,
            palette,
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
            icons::lyrics(26.0, palette.ink3),
            "No lyrics available for this track",
            "Lyrics weren't provided for this recording.",
            None,
            palette,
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

    let pad_x = if large { 24.0 } else { 14.0 };
    let mut root = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(0.0);

    // Non-scrolled contextual banners pinned above the lyrics viewport.
    let mut top_banners = Column::new()
        .width(Length::Fill)
        .spacing(8.0)
        .padding(Padding {
            top: 10.0,
            right: pad_x,
            bottom: 6.0,
            left: pad_x,
        });
    let mut has_banner = false;

    if has_synced && state.lyrics.lining_up {
        has_banner = true;
        top_banners = top_banners.push(line_up_banner(palette));
    } else if state.lyrics.card_picker_open {
        has_banner = true;
        top_banners = top_banners.push(card_picker_banner(
            state.lyrics.card_selected_lines.len(),
            state.lyrics.card_exporting,
            palette,
        ));
    }

    if let Some(caption) = lyrics_status_caption(lyrics) {
        has_banner = true;
        top_banners = top_banners.push(lyrics_info_caption(caption, palette));
    }

    if has_synced
        && state.lyrics.manual_scroll
        && active_idx.is_some()
        && !state.lyrics.lining_up
        && !state.lyrics.card_picker_open
    {
        has_banner = true;
        top_banners = top_banners.push(return_to_active_pill(palette));
    }

    if has_banner {
        root = root.push(top_banners);
    }

    let scroll_body: Element<'a, UiMessage> = if has_synced {
        synced_lyrics_list(state, lyrics, active_idx, palette, large)
    } else if let Some(plain) = plain_text {
        plain_lyrics_list(state, lyrics, plain, palette, large)
    } else {
        space().into()
    };

    let viewport = scrollable(scroll_body)
        .id(scroll_id)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_thin_scrollbar())
        .style(theme::subtle_scrollable_style(palette));

    root.push(viewport).into()
}

// ---------------------------------------------------------------------------
// Header: Segmented Pill Tabs + Close Control
// ---------------------------------------------------------------------------

fn panel_header<'a>(active_tab: PanelTab, palette: Palette) -> Element<'a, UiMessage> {
    let tabs = [
        (PanelTab::Playing, "Playing"),
        (PanelTab::Queue, "Queue"),
        (PanelTab::Lyrics, "Lyrics"),
        (PanelTab::Related, "Related"),
    ];

    let mut seg_row = Row::with_capacity(tabs.len())
        .spacing(2.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    for (tab, label) in tabs {
        let is_active = tab == active_tab;
        let tab_text = text(label)
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None);

        let tab_btn = button(
            container(tab_text)
                .width(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .clip(true),
        )
        .width(Length::Fill)
        .padding([6.0, 2.0])
        .style(segmented_tab_style(palette, is_active))
        .on_press(UiMessage::SelectPanelTab(tab));

        seg_row = seg_row.push(tab_btn);
    }

    let segmented_capsule = container(seg_row)
        .width(Length::Fill)
        .padding(3.0)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.raise)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        });

    let close_btn = icon_button(
        icons::close(15.0, palette.ink2).into(),
        28.0,
        false,
        palette,
        Some(UiMessage::ToggleSidePanel),
    );

    container(
        row![segmented_capsule, close_btn]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 10.0,
        right: 10.0,
        bottom: 10.0,
        left: 10.0,
    })
    .into()
}

// ---------------------------------------------------------------------------
// Tab 1: Playing
// ---------------------------------------------------------------------------

fn playing_tab<'a>(
    state: &'a UiState,
    palette: Palette,
    inner_width: f32,
) -> Element<'a, UiMessage> {
    let Some(track) = state.player.track.as_ref() else {
        return empty_state(
            icons::music(26.0, palette.ink3),
            "Nothing playing yet",
            "Pick a song, album, or playlist to start listening.",
            None,
            palette,
        );
    };

    const PAD_X: f32 = 16.0;
    let content_w = (inner_width - PAD_X * 2.0).max(200.0);

    // 1. Live RGBA inline video (16:9) or crisp large square cover art (up to 280px).
    let media_stage: Element<'a, UiMessage> = if state.show_inline_video
        && let Some(frame) = state
            .video_frame
            .as_ref()
            .filter(|f| is_valid_video_frame(f))
    {
        let video_w = content_w;
        let video_h = (video_w * 9.0 / 16.0).round().max(112.0);
        let handle = image::Handle::from_rgba(frame.width, frame.height, frame.rgba.to_vec());

        let video_img = image(handle)
            .width(Length::Fixed(video_w))
            .height(Length::Fixed(video_h))
            .content_fit(ContentFit::Contain)
            .border_radius(border::radius(12.0));

        container(video_img)
            .width(Length::Fixed(video_w))
            .height(Length::Fixed(video_h))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::BLACK)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: border::radius(12.0),
                },
                shadow: artwork_shadow(palette),
                ..container::Style::default()
            })
            .into()
    } else {
        let art_size = COVER_MAX_SIZE.min(content_w);
        let cover_url = track_cover_url(track, &state.images, 544);
        let art = cover(cover_url, art_size, 12.0, false, &state.images, palette);

        container(art)
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .style(move |_theme: &Theme| container::Style {
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: border::radius(12.0),
                },
                shadow: artwork_shadow(palette),
                ..container::Style::default()
            })
            .into()
    };

    let media_centered = container(media_stage)
        .width(Length::Fill)
        .align_x(Horizontal::Center);

    // 2. Compact "Video" / "Artwork" toggle pill + subtle stream info pill.
    let has_video_toggle = state.player.stream_video_quality.is_some()
        || state.video_frame.is_some()
        || track.video_type == VideoType::MusicVideo
        || state.show_inline_video;

    let stream_info = stream_info_label(state, track);

    let mut body = Column::new()
        .width(Length::Fill)
        .spacing(14.0)
        .padding(Padding {
            top: 16.0,
            right: PAD_X,
            bottom: 20.0,
            left: PAD_X,
        })
        .push(media_centered);

    if has_video_toggle || stream_info.is_some() {
        let mut pills = Row::new()
            .spacing(8.0)
            .align_y(Vertical::Center)
            .width(Length::Fill);

        if has_video_toggle {
            let showing_video = state.show_inline_video;
            let (toggle_icon, toggle_label): (Element<'a, UiMessage>, &'static str) =
                if showing_video {
                    (icons::disc(12.0, palette.on_accent).into(), "Artwork")
                } else {
                    (icons::video(12.0, palette.ink).into(), "Video")
                };

            let toggle_btn = button(
                row![
                    toggle_icon,
                    text(toggle_label)
                        .size(11.5)
                        .font(FONT_SEMIBOLD)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5.0)
                .align_y(Vertical::Center),
            )
            .padding([4.0, 10.0])
            .style(theme::pill_button_style(palette, showing_video))
            .on_press(UiMessage::ToggleInlineVideo);

            pills = pills.push(toggle_btn);
        }

        if let Some(info_label) = stream_info {
            let info_badge = container(
                text(info_label)
                    .size(11.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .padding([4.0, 9.0])
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.raise)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: 999.0.into(),
                },
                ..container::Style::default()
            });

            pills = pills.push(info_badge);
        }

        body = body.push(pills.wrap().vertical_spacing(6.0));
    }

    // 3. Track title (20px..16px), clickable artist links, clickable album link.
    let mut meta_col = Column::new()
        .width(Length::Fill)
        .spacing(5.0)
        .push(fit_title(&track.title, 20.0, 16.0, palette.ink));

    if let Some(artists_el) = clickable_artists_row(track, palette) {
        meta_col = meta_col.push(artists_el);
    }

    if let Some(album_el) = clickable_album_row(track, palette) {
        meta_col = meta_col.push(album_el);
    }

    body = body.push(meta_col);

    // 4. Quick action row: Like, Add to playlist, Download/Downloaded badge, Fullscreen Stage.
    body = body.push(playing_quick_actions(state, track, palette));

    // 5. Subtle "Up next" preview card when another track follows in the queue.
    if let Some(next_item) = next_upcoming_queue_item(state) {
        body = body.push(up_next_preview_card(next_item, &state.images, palette));
    }

    scrollable(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_thin_scrollbar())
        .style(theme::subtle_scrollable_style(palette))
        .into()
}

fn clickable_artists_row<'a>(track: &'a Track, palette: Palette) -> Option<Element<'a, UiMessage>> {
    let valid_artists: Vec<&ytmusic_core::Link> = track
        .artists
        .iter()
        .filter(|link| !link.text.trim().is_empty())
        .collect();

    if !valid_artists.is_empty() {
        let mut links = Row::new()
            .spacing(0.0)
            .align_y(Vertical::Center)
            .width(Length::Fill);
        for (idx, artist) in valid_artists.iter().enumerate() {
            if idx > 0 {
                links = links.push(
                    text(", ")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.ink3)
                        .shaping(text::Shaping::Auto),
                );
            }

            if let Some(target) = artist.browse.as_ref() {
                links = links.push(
                    button(
                        text(artist.text.as_str())
                            .size(13.5)
                            .font(FONT_MEDIUM)
                            .shaping(text::Shaping::Auto),
                    )
                    .padding([1.0, 0.0])
                    .style(inline_link_button_style(palette, palette.ink2))
                    .on_press(UiMessage::OpenBrowse(target.clone())),
                );
            } else {
                links = links.push(
                    text(artist.text.as_str())
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.ink2)
                        .shaping(text::Shaping::Auto),
                );
            }
        }
        return Some(links.wrap().vertical_spacing(2.0).into());
    }

    let author = track.author.trim();
    if author.is_empty() {
        return None;
    }

    if let Some(channel_id) = track.channel_id.as_deref().filter(|id| !id.is_empty()) {
        let target = BrowseTarget {
            id: channel_id.to_owned(),
            params: None,
            kind: Some(ItemKind::Artist),
        };
        Some(
            button(
                text(author)
                    .size(13.5)
                    .font(FONT_MEDIUM)
                    .shaping(text::Shaping::Auto),
            )
            .padding([1.0, 0.0])
            .style(inline_link_button_style(palette, palette.ink2))
            .on_press(UiMessage::OpenBrowse(target))
            .into(),
        )
    } else {
        Some(
            text(author)
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .into(),
        )
    }
}

fn clickable_album_row<'a>(track: &'a Track, palette: Palette) -> Option<Element<'a, UiMessage>> {
    let album = track.album.as_ref()?;
    let label = album.text.trim();
    if label.is_empty() {
        return None;
    }

    let album_el: Element<'a, UiMessage> = if let Some(target) = album.browse.as_ref() {
        button(
            text(label)
                .size(12.5)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([1.0, 0.0])
        .style(inline_link_button_style(palette, palette.ink3))
        .on_press(UiMessage::OpenBrowse(target.clone()))
        .into()
    } else {
        text(label)
            .size(12.5)
            .color(palette.ink3)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .into()
    };

    Some(
        row![icons::disc(12.5, palette.ink3), album_el]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .into(),
    )
}

fn playing_quick_actions<'a>(
    state: &'a UiState,
    track: &'a Track,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let like_status = state.effective_like(&track.id, track.like_status);
    let is_liked = like_status == LikeStatus::Like;

    let like_btn = icon_button(
        icons::thumbs_up(16.0, if is_liked { palette.accent } else { palette.ink2 }).into(),
        36.0,
        is_liked,
        palette,
        Some(UiMessage::ToggleLikeCurrent),
    );

    let add_playlist_btn = icon_button(
        icons::list_plus(16.0, palette.ink2).into(),
        36.0,
        false,
        palette,
        Some(UiMessage::OpenAddToPlaylistModal {
            video_id: track.id.clone(),
            title: track.title.clone(),
        }),
    );

    let download_control: Option<Element<'a, UiMessage>> =
        if state.is_track_downloaded(&track.id) {
            let badge = button(
                row![
                    icons::check_circle(13.5, palette.success),
                    text("Downloaded")
                        .size(11.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.success)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5.0)
                .align_y(Vertical::Center),
            )
            .padding([6.0, 10.0])
            .style(downloaded_badge_button_style(palette))
            .on_press(UiMessage::Navigate(Route::Downloads {
                collection_id: None,
            }));
            Some(badge.into())
        } else if let Some(progress) = state.track_download_progress(&track.id) {
            let progress_badge = button(
                row![
                    icons::download(13.5, palette.accent),
                    text(format!("{}%", progress.min(100)))
                        .size(11.5)
                        .font(FONT_MONO_MEDIUM)
                        .color(palette.accent)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5.0)
                .align_y(Vertical::Center),
            )
            .padding([6.0, 10.0])
            .style(downloading_badge_button_style(palette))
            .on_press(UiMessage::CancelDownloadTrack(track.id.clone()));
            Some(progress_badge.into())
        } else if !track.is_live {
            Some(icon_button(
                icons::circle_arrow_down(16.0, palette.ink2).into(),
                36.0,
                false,
                palette,
                Some(UiMessage::DownloadTrack(item_from_track(track))),
            ))
        } else {
            None
        };

    let stage_btn = icon_button(
        icons::maximize(16.0, palette.ink2).into(),
        36.0,
        false,
        palette,
        Some(UiMessage::OpenStage(true)),
    );

    let mut actions = Row::new()
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(like_btn)
        .push(add_playlist_btn);

    if let Some(dl) = download_control {
        actions = actions.push(dl);
    }

    actions = actions.push(space::horizontal()).push(stage_btn);

    container(actions)
        .width(Length::Fill)
        .padding([6.0, 8.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn next_upcoming_queue_item(state: &UiState) -> Option<&QueueItem> {
    let next_idx = state.player.current_index.map_or(0, |cur| cur + 1);
    state.player.queue.get(next_idx)
}

fn up_next_preview_card<'a>(
    next_item: &'a QueueItem,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let thumb = cover(
        track_cover_url(&next_item.track, images, 96),
        36.0,
        6.0,
        false,
        images,
        palette,
    );

    let artist = display_track_artists(&next_item.track);

    let info_col = column![
        text("UP NEXT")
            .size(10.0)
            .font(FONT_BOLD)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
        container(
            text(next_item.track.title.as_str())
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
        container(
            text(artist)
                .size(11.5)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(1.0)
    .width(Length::Fill);

    let card_row = row![thumb, info_col, icons::chevron_right(14.0, palette.ink3)]
        .spacing(10.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    button(card_row)
        .width(Length::Fill)
        .padding([8.0, 10.0])
        .style(surface_card_button_style(palette))
        .on_press(UiMessage::SelectPanelTab(PanelTab::Queue))
        .into()
}

// ---------------------------------------------------------------------------
// Tab 2: Queue
// ---------------------------------------------------------------------------

fn queue_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let total = state.player.queue.len();
    let upcoming_count = count_upcoming_tracks(state);

    let count_text = if total == 1 {
        "1 track".to_owned()
    } else {
        format!("{total} tracks")
    };

    let mut header_row = row![
        text("Up next")
            .size(14.5)
            .font(FONT_BOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::None),
        text(count_text)
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
    ]
    .spacing(8.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    if upcoming_count > 0 {
        let clear_btn = button(
            text("Clear")
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .padding([4.0, 9.0])
        .style(theme::ghost_button_style(palette))
        .on_press(UiMessage::QueueClearUpcoming);

        header_row = header_row.push(clear_btn);
    }

    let header = container(header_row)
        .width(Length::Fill)
        .padding([10.0, 14.0]);

    if state.player.queue.is_empty() {
        return column![
            header,
            horizontal_divider(palette),
            empty_state(
                icons::list_music(26.0, palette.ink3),
                "Queue is empty",
                "Play a song, album, or radio to fill your queue.",
                None,
                palette,
            ),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(0.0)
        .into();
    }

    let mut list = Column::with_capacity(total + 1)
        .spacing(4.0)
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 8.0,
            bottom: 16.0,
            left: 8.0,
        });

    let mut shown_autoplay_divider = false;
    let phase = state.anim_time * 4.0;
    let is_playing = state.is_playing();

    for (idx, q_item) in state.player.queue.iter().enumerate() {
        if q_item.is_automix && !shown_autoplay_divider {
            shown_autoplay_divider = true;
            list = list.push(autoplay_divider(palette));
        }

        let is_current = state.player.current_index == Some(idx);
        let is_past = state.player.current_index.is_some_and(|cur| idx < cur);

        list = list.push(queue_row(
            q_item,
            idx,
            total,
            is_current,
            is_past,
            is_playing,
            phase,
            &state.images,
            palette,
        ));
    }

    let scroll = scrollable(list)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_thin_scrollbar())
        .style(theme::subtle_scrollable_style(palette));

    column![header, horizontal_divider(palette), scroll]
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(0.0)
        .into()
}

#[allow(clippy::too_many_arguments)]
fn queue_row<'a>(
    q_item: &'a QueueItem,
    idx: usize,
    total: usize,
    is_current: bool,
    is_past: bool,
    is_playing: bool,
    phase: f32,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let thumb = cover(
        track_cover_url(&q_item.track, images, 96),
        40.0,
        6.0,
        false,
        images,
        palette,
    );

    let title_color = if is_current {
        palette.accent
    } else if is_past {
        palette.ink2
    } else {
        palette.ink
    };

    let title_label = container(
        text(q_item.track.title.as_str())
            .size(13.0)
            .font(if is_current {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .line_height(1.2)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let title_line: Element<'a, UiMessage> = if is_current {
        row![
            playing_bars(phase, is_playing, palette.accent, 13.0),
            title_label,
        ]
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .into()
    } else {
        title_label.into()
    };

    let artist_text = display_track_artists(&q_item.track);
    let artist_color = if is_past {
        palette.ink3
    } else {
        palette.ink2
    };

    let mut sub_row = Row::new()
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(
            container(
                text(artist_text)
                    .size(11.5)
                    .line_height(1.2)
                    .color(artist_color)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );

    if q_item.track.duration_seconds > 0 {
        sub_row = sub_row.push(
            text(clock(f64::from(q_item.track.duration_seconds)))
                .size(11.0)
                .font(Font::MONOSPACE)
                .color(palette.ink3)
                .wrapping(text::Wrapping::None),
        );
    }

    let meta_col = column![title_line, sub_row]
        .spacing(3.0)
        .width(Length::Fill);

    let main_btn = button(
        row![thumb, meta_col]
            .spacing(9.0)
            .align_y(Vertical::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([5.0, 4.0])
    .style(queue_item_main_style(palette, is_current))
    .on_press(UiMessage::PlayQueueIndex(idx));

    let can_up = idx > 0;
    let can_down = idx + 1 < total;

    let up_btn = compact_row_action_btn(
        icons::chevron_up(
            12.0,
            if can_up {
                palette.ink2
            } else {
                palette.ink3.scale_alpha(0.35)
            },
        )
        .into(),
        palette,
        can_up.then_some(UiMessage::QueueMoveItem {
            from: idx,
            to: idx.saturating_sub(1),
        }),
    );

    let down_btn = compact_row_action_btn(
        icons::chevron_down(
            12.0,
            if can_down {
                palette.ink2
            } else {
                palette.ink3.scale_alpha(0.35)
            },
        )
        .into(),
        palette,
        can_down.then_some(UiMessage::QueueMoveItem {
            from: idx,
            to: idx + 1,
        }),
    );

    let remove_btn = compact_row_action_btn(
        icons::close(12.0, palette.ink3).into(),
        palette,
        Some(UiMessage::QueueRemoveIndex(idx)),
    );

    let actions = row![up_btn, down_btn, remove_btn]
        .spacing(1.0)
        .align_y(Vertical::Center);

    container(
        row![main_btn, actions]
            .spacing(4.0)
            .align_y(Vertical::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 2.0,
        right: 6.0,
        bottom: 2.0,
        left: 4.0,
    })
    .style(move |_theme: &Theme| {
        if is_current {
            container::Style {
                background: Some(Background::Color(palette.raise2)),
                border: Border {
                    color: palette.accent.scale_alpha(0.30),
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            }
        } else {
            container::Style {
                background: None,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            }
        }
    })
    .into()
}

fn autoplay_divider<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let line = || {
        rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
            color: palette.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
    };

    let pill = row![
        icons::sparkles(11.0, palette.ink3),
        text("AUTOPLAY")
            .size(10.5)
            .font(FONT_SEMIBOLD)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(5.0)
    .align_y(Vertical::Center);

    container(
        row![line(), pill, line()]
            .spacing(8.0)
            .align_y(Vertical::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 10.0,
        right: 6.0,
        bottom: 6.0,
        left: 6.0,
    })
    .into()
}

// ---------------------------------------------------------------------------
// Tab 3: Lyrics (Unmasked Footer Toolbar + Shared Lines Renderer)
// ---------------------------------------------------------------------------

fn lyrics_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let has_synced = state
        .lyrics
        .lyrics
        .as_ref()
        .is_some_and(|l| !l.lines.is_empty());
    let has_plain = state.lyrics.lyrics.as_ref().is_some_and(|l| {
        l.plain
            .as_deref()
            .is_some_and(|text_body| !text_body.trim().is_empty())
    });
    let show_toolbar =
        state.player.track.is_some() && !state.lyrics.loading && (has_synced || has_plain);

    let viewport = container(lyrics_lines_view(
        state,
        palette,
        false,
        LYRICS_SCROLLABLE_ID,
    ))
    .width(Length::Fill)
    .height(Length::Fill);

    let mut col = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(0.0)
        .push(viewport);

    // Separate, unmasked non-scrolled footer container cleanly below the viewport.
    if show_toolbar {
        col = col
            .push(horizontal_divider(palette))
            .push(lyrics_sync_toolbar(state, palette, has_synced));
    }

    col.into()
}

fn lyrics_sync_toolbar<'a>(
    state: &'a UiState,
    palette: Palette,
    has_synced: bool,
) -> Element<'a, UiMessage> {
    let mut footer_col = Column::new().width(Length::Fill).spacing(8.0);

    if has_synced {
        let offset_active = state.lyrics.offset_secs.abs() >= 0.005;
        let offset_label = format_sync_offset(state.lyrics.offset_secs);

        let minus_btn = button(
            text("-0.25s")
                .size(11.5)
                .font(FONT_MONO_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([4.0, 8.0])
        .style(sync_nudge_button_style(palette, false))
        .on_press(UiMessage::LyricsNudgeOffset(-0.25));

        let readout_btn = button(
            text(offset_label)
                .size(11.5)
                .font(FONT_MONO_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([4.0, 9.0])
        .style(sync_nudge_button_style(palette, offset_active))
        .on_press(UiMessage::LyricsResetOffset);

        let plus_btn = button(
            text("+0.25s")
                .size(11.5)
                .font(FONT_MONO_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([4.0, 8.0])
        .style(sync_nudge_button_style(palette, false))
        .on_press(UiMessage::LyricsNudgeOffset(0.25));

        let nudge_row = row![
            text("Sync")
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(palette.ink3)
                .wrapping(text::Wrapping::None),
            space::horizontal(),
            minus_btn,
            readout_btn,
            plus_btn,
        ]
        .spacing(5.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

        footer_col = footer_col.push(nudge_row);
    }

    let mut action_row = Row::new()
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    if has_synced {
        let lining_up = state.lyrics.lining_up;
        let line_up_icon_color = if lining_up {
            palette.on_accent
        } else {
            palette.ink
        };
        let line_up_btn = button(
            container(
                row![
                    icons::clock(13.0, line_up_icon_color),
                    text("Line up")
                        .size(12.0)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .align_x(Horizontal::Center),
        )
        .width(Length::FillPortion(1))
        .padding([6.0, 10.0])
        .style(theme::pill_button_style(palette, lining_up))
        .on_press(UiMessage::LyricsToggleLineUp);

        action_row = action_row.push(line_up_btn);
    }

    let card_open = state.lyrics.card_picker_open;
    let card_icon_color = if card_open {
        palette.on_accent
    } else {
        palette.ink
    };
    let card_btn = button(
        container(
            row![
                icons::share(13.0, card_icon_color),
                text("Card")
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .align_x(Horizontal::Center),
    )
    .width(Length::FillPortion(1))
    .padding([6.0, 10.0])
    .style(theme::pill_button_style(palette, card_open))
    .on_press(UiMessage::LyricsToggleCardPicker);

    action_row = action_row.push(card_btn);
    footer_col = footer_col.push(action_row);

    container(footer_col)
        .width(Length::Fill)
        .padding([10.0, 12.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            ..container::Style::default()
        })
        .into()
}

fn synced_lyrics_list<'a>(
    state: &'a UiState,
    lyrics: &'a Lyrics,
    active_idx: Option<usize>,
    palette: Palette,
    large: bool,
) -> Element<'a, UiMessage> {
    let font_size = if large { 26.0 } else { 16.0 };
    let line_spacing = if large { 14.0 } else { 10.0 };
    let pad_x = if large { 24.0 } else { 12.0 };
    let pad_top = if large { 22.0 } else { 12.0 };
    let pad_bottom = if large { 72.0 } else { 36.0 };
    let btn_pad = if large { [6.0, 10.0] } else { [4.0, 8.0] };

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
    let lining_up = state.lyrics.lining_up;

    for (idx, line) in lyrics.lines.iter().enumerate() {
        let is_active = active_idx == Some(idx);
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
                palette.ink
            } else {
                palette.ink3
            }
        } else if is_active {
            palette.ink
        } else {
            palette.ink3
        };

        // Strict uniform typography across active, past, and upcoming lines:
        // identical size, bold weight, line height, and padding — color-only transition.
        let line_el = text(display_text)
            .size(font_size)
            .font(FONT_BOLD)
            .line_height(1.45_f32)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill);

        let line_btn = button(line_el)
            .width(Length::Fill)
            .padding(btn_pad)
            .style(lyric_line_button_style(palette, base_color, is_selected))
            .on_press(on_click);

        lines_col = lines_col.push(line_btn);
    }

    if let Some(attribution) = format_lyrics_source(lyrics.source.as_deref()) {
        lines_col = lines_col.push(
            container(
                text(attribution)
                    .size(11.5)
                    .color(palette.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .padding(Padding {
                top: 12.0,
                right: 8.0,
                bottom: 0.0,
                left: 8.0,
            }),
        );
    }

    lines_col.into()
}

fn plain_lyrics_list<'a>(
    state: &'a UiState,
    lyrics: &'a Lyrics,
    plain: &'a str,
    palette: Palette,
    large: bool,
) -> Element<'a, UiMessage> {
    let font_size = if large { 22.0 } else { 15.0 };
    let pad_x = if large { 24.0 } else { 16.0 };
    let pad_top = if large { 22.0 } else { 14.0 };
    let pad_bottom = if large { 64.0 } else { 32.0 };

    let mut col = Column::new()
        .width(Length::Fill)
        .spacing(if large { 10.0 } else { 6.0 })
        .padding(Padding {
            top: pad_top,
            right: pad_x,
            bottom: pad_bottom,
            left: pad_x,
        });

    if state.lyrics.card_picker_open {
        for (idx, raw_line) in plain.lines().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                col = col.push(space().height(Length::Fixed(8.0)));
                continue;
            }
            let is_selected = state.lyrics.card_selected_lines.contains(&idx);
            let base_color = if is_selected {
                palette.ink
            } else {
                palette.ink2
            };
            let line_btn = button(
                text(trimmed)
                    .size(font_size)
                    .font(FONT_MEDIUM)
                    .line_height(1.5_f32)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding([4.0, 8.0])
            .style(lyric_line_button_style(palette, base_color, is_selected))
            .on_press(UiMessage::LyricsToggleCardLine(idx));

            col = col.push(line_btn);
        }
    } else {
        col = col.push(
            text(plain)
                .size(font_size)
                .font(FONT_MEDIUM)
                .line_height(1.55_f32)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        );
    }

    if let Some(attribution) = format_lyrics_source(lyrics.source.as_deref()) {
        col = col.push(
            container(
                text(attribution)
                    .size(11.5)
                    .color(palette.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .padding(Padding {
                top: 14.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }

    col.into()
}

fn line_up_banner<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let bg_alpha = if palette.dark { 0.16 } else { 0.12 };
    let banner_row = row![
        icons::lyrics(14.0, palette.accent),
        text("Tap the line you hear right now")
            .size(12.5)
            .font(FONT_SEMIBOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
        button(icons::close(13.0, palette.ink2))
            .padding(4.0)
            .style(theme::ghost_button_style(palette))
            .on_press(UiMessage::LyricsToggleLineUp),
    ]
    .spacing(8.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(banner_row)
        .width(Length::Fill)
        .padding([8.0, 10.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.accent.scale_alpha(bg_alpha))),
            border: Border {
                color: palette.accent.scale_alpha(0.42),
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn card_picker_banner<'a>(
    selected_count: usize,
    exporting: bool,
    palette: Palette,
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
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None),
    )
    .padding([5.0, 10.0])
    .style(theme::accent_button_style(palette))
    .on_press_maybe(can_export.then_some(UiMessage::LyricsExportCardPng));

    let cancel_btn = button(icons::close(13.0, palette.ink2))
        .padding(4.0)
        .style(theme::ghost_button_style(palette))
        .on_press(UiMessage::LyricsToggleCardPicker);

    let bg_alpha = if palette.dark { 0.14 } else { 0.10 };
    container(
        row![
            text(prompt_label)
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.ink)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
            export_btn,
            cancel_btn,
        ]
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([8.0, 10.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(palette.accent.scale_alpha(bg_alpha))),
        border: Border {
            color: palette.accent.scale_alpha(0.35),
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn lyrics_info_caption<'a>(caption: &'static str, palette: Palette) -> Element<'a, UiMessage> {
    container(
        row![
            icons::info(13.0, palette.ink3),
            text(caption)
                .size(11.5)
                .color(palette.ink3)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        ]
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([6.0, 10.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(palette.raise)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn return_to_active_pill<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(
        button(
            row![
                icons::lyrics(12.0, palette.ink),
                text("Return to active line")
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center),
        )
        .padding([5.0, 12.0])
        .style(theme::pill_button_style(palette, false))
        .on_press(UiMessage::LyricsReturnToActive),
    )
    .width(Length::Fill)
    .align_x(Horizontal::Center)
    .into()
}

fn lyrics_loading_skeleton<'a>(palette: Palette, large: bool) -> Element<'a, UiMessage> {
    const LINE_PORTIONS: [u16; 8] = [76, 58, 86, 48, 72, 82, 54, 66];
    let bar_h = if large { 22.0 } else { 14.0 };
    let gap = if large { 18.0 } else { 12.0 };
    let pad = if large { 24.0 } else { 16.0 };

    let mut col = Column::with_capacity(LINE_PORTIONS.len())
        .width(Length::Fill)
        .spacing(gap)
        .padding(pad);

    for (i, &portion) in LINE_PORTIONS.iter().enumerate() {
        let fill = if i == 1 {
            palette.raise2
        } else {
            palette.raise.scale_alpha(0.75)
        };
        let bar = container(space())
            .width(Length::FillPortion(portion))
            .height(Length::Fixed(bar_h))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 7.0.into(),
                },
                ..container::Style::default()
            });

        let row_line = row![bar, space().width(Length::FillPortion(100 - portion))]
            .width(Length::Fill);

        col = col.push(row_line);
    }

    container(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Tab 4: Related
// ---------------------------------------------------------------------------

fn related_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    if state.related_loading && state.related_page.is_none() {
        return container(skeleton_rows(6, palette))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(12.0)
            .into();
    }

    let Some(page) = state.related_page.as_ref() else {
        if state.player.track.is_none() {
            return empty_state(
                icons::compass(26.0, palette.ink3),
                "Nothing playing yet",
                "Play a track to discover related songs, albums, and artists.",
                None,
                palette,
            );
        }
        return empty_state(
            icons::compass(26.0, palette.ink3),
            "No related music yet",
            "We couldn't find related recommendations for this track.",
            None,
            palette,
        );
    };

    let visible_sections: Vec<&Section> = page
        .sections
        .iter()
        .filter(|s| {
            !s.items.is_empty()
                || s.text
                    .as_deref()
                    .is_some_and(|txt| !txt.trim().is_empty())
        })
        .collect();

    if visible_sections.is_empty() {
        return empty_state(
            icons::compass(26.0, palette.ink3),
            "No related music yet",
            "We couldn't find related recommendations for this track.",
            None,
            palette,
        );
    }

    let mut sections_col = Column::with_capacity(visible_sections.len())
        .width(Length::Fill)
        .spacing(20.0)
        .padding(Padding {
            top: 12.0,
            right: 12.0,
            bottom: 20.0,
            left: 12.0,
        });

    for section in visible_sections {
        sections_col = sections_col.push(related_section(state, section, palette));
    }

    scrollable(sections_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_thin_scrollbar())
        .style(theme::subtle_scrollable_style(palette))
        .into()
}

fn related_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new().width(Length::Fill).spacing(10.0);

    let title_str = section
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let strap_str = section
        .strapline
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if title_str.is_some() || strap_str.is_some() || section.more.is_some() {
        let mut heading_col = Column::new().spacing(2.0).width(Length::Fill);
        if let Some(strap) = strap_str {
            heading_col = heading_col.push(
                text(strap.to_uppercase())
                    .size(10.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink3)
                    .wrapping(text::Wrapping::None),
            );
        }
        if let Some(title) = title_str {
            heading_col = heading_col.push(
                text(title)
                    .size(14.5)
                    .font(FONT_BOLD)
                    .color(palette.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        }

        let mut header_row = Row::new()
            .spacing(8.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .push(heading_col);

        if let Some(more_target) = section.more.as_ref() {
            let more_btn = button(
                row![
                    text("More")
                        .size(12.0)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                    icons::chevron_right(13.0, palette.ink2),
                ]
                .spacing(3.0)
                .align_y(Vertical::Center),
            )
            .padding([4.0, 8.0])
            .style(theme::ghost_button_style(palette))
            .on_press(UiMessage::OpenBrowse(more_target.clone()));

            header_row = header_row.push(more_btn);
        }

        col = col.push(header_row);
    }

    match section.layout {
        SectionLayout::Message => {
            if let Some(body_text) = section
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let bio_card = container(
                    text(body_text)
                        .size(12.5)
                        .line_height(1.48_f32)
                        .color(palette.ink2)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .width(Length::Fill),
                )
                .width(Length::Fill)
                .padding([12.0, 12.0])
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(palette.surface)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 10.0.into(),
                    },
                    ..container::Style::default()
                });

                col = col.push(bio_card);
            }
        }
        SectionLayout::Moods => {
            let tiles: Vec<Element<'a, UiMessage>> = section
                .items
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    let target = item.browse.clone()?;
                    Some(cards::mood_tile(
                        item,
                        idx,
                        palette,
                        UiMessage::OpenBrowse(target),
                    ))
                })
                .collect();

            if !tiles.is_empty() {
                col = col.push(cards::card_grid(tiles, 2, 8.0));
            }
        }
        SectionLayout::Tracks => {
            col = col.push(related_tracks_list(state, section, palette));
        }
        SectionLayout::Cards | SectionLayout::Grid | SectionLayout::Feature => {
            let all_playable_without_browse = !section.items.is_empty()
                && section
                    .items
                    .iter()
                    .all(|it| it.kind.is_playable_track() && it.browse.is_none());

            if all_playable_without_browse {
                col = col.push(related_tracks_list(state, section, palette));
            } else {
                let card_els: Vec<Element<'a, UiMessage>> = section
                    .items
                    .iter()
                    .map(|item| related_card(state, item, &section.items, palette))
                    .collect();

                col = col.push(cards::card_shelf(card_els, 10.0));
            }
        }
    }

    col.into()
}

fn related_tracks_list<'a>(
    state: &'a UiState,
    section: &'a Section,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut rows = Column::with_capacity(section.items.len())
        .spacing(4.0)
        .width(Length::Fill);

    let phase = state.anim_time * 4.0;
    let is_playing = state.is_playing();

    for item in &section.items {
        let video_id = item
            .video_id
            .as_deref()
            .or_else(|| item.play.as_ref().and_then(|ep| ep.video_id.as_deref()));
        let is_current = video_id.is_some_and(|vid| state.is_track_current(vid));
        let thumb_url = item_cover_url(item, &state.images, 96);

        let thumb = cover(
            thumb_url,
            40.0,
            6.0,
            item.kind == ItemKind::Artist,
            &state.images,
            palette,
        );

        let title_color = if item.unavailable {
            palette.ink3
        } else if is_current {
            palette.accent
        } else {
            palette.ink
        };

        let title_text = container(
            text(item.title.as_str())
                .size(13.0)
                .font(if is_current {
                    FONT_SEMIBOLD
                } else {
                    FONT_MEDIUM
                })
                .line_height(1.2)
                .color(title_color)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true);

        let title_row: Element<'a, UiMessage> = if is_current {
            row![
                playing_bars(phase, is_playing, palette.accent, 13.0),
                title_text,
            ]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .into()
        } else {
            title_text.into()
        };

        let subtitle = related_item_subtitle(item);
        let mut sub_row = Row::new()
            .spacing(6.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .push(
                container(
                    text(subtitle)
                        .size(11.5)
                        .line_height(1.2)
                        .color(palette.ink2)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                )
                .width(Length::Fill)
                .clip(true),
            );

        if let Some(dur) = item
            .duration
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            sub_row = sub_row.push(
                text(dur)
                    .size(11.0)
                    .font(Font::MONOSPACE)
                    .color(palette.ink3)
                    .wrapping(text::Wrapping::None),
            );
        }

        let meta_col = column![title_row, sub_row]
            .spacing(2.0)
            .width(Length::Fill);

        let row_btn = button(
            row![thumb, meta_col]
                .spacing(9.0)
                .align_y(Vertical::Center)
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([6.0, 6.0])
        .style(queue_item_main_style(palette, is_current))
        .on_press_maybe(
            (!item.unavailable)
                .then(|| related_item_primary_action(item, &section.items))
                .flatten(),
        );

        let mut line = Row::new()
            .spacing(4.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .push(row_btn);

        if item.kind.is_playable_track() && !item.unavailable {
            line = line.push(compact_row_action_btn(
                icons::plus(13.0, palette.ink2).into(),
                palette,
                Some(UiMessage::AddToQueueItem(item.clone())),
            ));
        }

        let row_shell = container(line)
            .width(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: is_current.then_some(Background::Color(palette.raise2)),
                border: Border {
                    color: if is_current {
                        palette.accent.scale_alpha(0.28)
                    } else {
                        Color::TRANSPARENT
                    },
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            });

        rows = rows.push(row_shell);
    }

    rows.into()
}

fn related_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    section_items: &'a [Item],
    palette: Palette,
) -> Element<'a, UiMessage> {
    let video_id = item
        .video_id
        .as_deref()
        .or_else(|| item.play.as_ref().and_then(|ep| ep.video_id.as_deref()));
    let is_current = video_id.is_some_and(|vid| state.is_track_current(vid));
    let is_downloaded = video_id.is_some_and(|vid| state.is_track_downloaded(vid));

    let on_open = if let Some(target) = item.browse.as_ref() {
        UiMessage::OpenBrowse(target.clone())
    } else if let Some(msg) = related_item_primary_action(item, section_items) {
        msg
    } else {
        UiMessage::Noop
    };

    let on_play = if item.kind.is_playable_track() {
        Some(UiMessage::PlayItem {
            item: item.clone(),
            context_items: section_items.to_vec(),
            playlist_id: item
                .playlist_id
                .clone()
                .or_else(|| item.play.as_ref().and_then(|ep| ep.playlist_id.clone())),
        })
    } else {
        item.play
            .as_ref()
            .map(|ep| UiMessage::PlayWatchEndpoint(ep.clone()))
    };

    cards::card(
        item,
        RELATED_CARD_WIDTH,
        is_current,
        state.is_playing(),
        is_downloaded,
        &state.images,
        palette,
        CardActions {
            on_open,
            on_play,
            on_menu: None,
        },
    )
}

fn related_item_primary_action(item: &Item, section_items: &[Item]) -> Option<UiMessage> {
    if item.kind.is_playable_track() {
        Some(UiMessage::PlayItem {
            item: item.clone(),
            context_items: section_items.to_vec(),
            playlist_id: item
                .playlist_id
                .clone()
                .or_else(|| item.play.as_ref().and_then(|ep| ep.playlist_id.clone())),
        })
    } else if let Some(target) = item.browse.as_ref() {
        Some(UiMessage::OpenBrowse(target.clone()))
    } else {
        item.play
            .as_ref()
            .map(|ep| UiMessage::PlayWatchEndpoint(ep.clone()))
    }
}

// ---------------------------------------------------------------------------
// Shared Pure Helpers & Widget Styles
// ---------------------------------------------------------------------------

fn clamp_panel_width(raw: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH)
    } else {
        PANEL_DEFAULT_WIDTH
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

fn track_cover_url<'a>(track: &'a Track, images: &ImageCache, min_size: u32) -> Option<&'a str> {
    if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty())
        && images.get(local).is_some()
    {
        return Some(local);
    }
    if let Some(best) = best_thumbnail(&track.thumbnails, min_size)
        && images.get(best).is_some()
    {
        return Some(best);
    }
    if let Some(any_cached) = track
        .thumbnails
        .iter()
        .map(|t| t.url.as_str())
        .find(|u| !u.is_empty() && images.get(u).is_some())
    {
        return Some(any_cached);
    }
    best_thumbnail(&track.thumbnails, min_size)
        .or_else(|| track.local_cover_path.as_deref().filter(|s| !s.is_empty()))
}

fn item_cover_url<'a>(item: &'a Item, images: &ImageCache, min_size: u32) -> Option<&'a str> {
    if let Some(best) = best_thumbnail(&item.thumbs, min_size)
        && images.get(best).is_some()
    {
        return Some(best);
    }
    if let Some(any_cached) = item
        .thumbs
        .iter()
        .map(|t| t.url.as_str())
        .find(|u| !u.is_empty() && images.get(u).is_some())
    {
        return Some(any_cached);
    }
    best_thumbnail(&item.thumbs, min_size)
}

fn format_codec_label(raw: &str) -> String {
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
    } else if lower.contains("pcm") || lower.contains("wav") {
        "PCM".to_owned()
    } else {
        let mut chars = trimmed.chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            None => String::new(),
        }
    }
}

fn stream_info_label(state: &UiState, track: &Track) -> Option<String> {
    let mut parts: Vec<String> = Vec::with_capacity(4);

    if track.is_live {
        parts.push("Live".to_owned());
    } else if state.player.is_local {
        parts.push("Downloaded".to_owned());
    }

    if let Some(codec) = state
        .player
        .stream_codec
        .as_deref()
        .map(format_codec_label)
        .filter(|s| !s.is_empty())
    {
        parts.push(codec);
    }

    if let Some(kbps) = state.player.stream_bitrate_kbps.filter(|&b| b > 0) {
        parts.push(format!("{kbps} kbps"));
    }

    if let Some(vq) = state
        .player
        .stream_video_quality
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && (state.show_inline_video || parts.is_empty())
    {
        parts.push(vq.to_owned());
    }

    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn display_track_artists(track: &Track) -> String {
    let joined = track
        .artists
        .iter()
        .map(|link| link.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !joined.is_empty() {
        joined
    } else {
        track.author.trim().to_owned()
    }
}

fn related_item_subtitle(item: &Item) -> String {
    let artists = item
        .artists
        .iter()
        .map(|link| link.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !artists.is_empty() {
        return artists;
    }
    item.details
        .iter()
        .map(|link| link.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn count_upcoming_tracks(state: &UiState) -> usize {
    match state.player.current_index {
        Some(cur) if cur < state.player.queue.len() => {
            state.player.queue.len().saturating_sub(cur + 1)
        }
        _ => state.player.queue.len(),
    }
}

fn item_from_track(track: &Track) -> Item {
    let kind = match track.video_type {
        VideoType::MusicVideo => ItemKind::Video,
        VideoType::PodcastEpisode => ItemKind::Episode,
        _ => ItemKind::Song,
    };

    Item {
        key: track.id.clone(),
        kind,
        title: track.title.clone(),
        artists: track.artists.clone(),
        album: track.album.clone(),
        details: Vec::new(),
        thumbs: track.thumbnails.clone(),
        duration: (track.duration_seconds > 0).then(|| clock(f64::from(track.duration_seconds))),
        plays: None,
        explicit: false,
        unavailable: false,
        video_id: Some(track.id.clone()),
        playlist_id: track.playlist_id.clone(),
        set_video_id: None,
        play: Some(WatchEndpoint {
            video_id: Some(track.id.clone()),
            playlist_id: track.playlist_id.clone(),
            params: None,
            index: None,
        }),
        shuffle: None,
        radio: None,
        browse: None,
        like_status: Some(track.like_status),
        in_library: None,
        library_tokens: None,
    }
}

fn format_sync_offset(offset_secs: f64) -> String {
    let val = if offset_secs.is_finite() {
        offset_secs
    } else {
        0.0
    };
    if val.abs() < 0.005 {
        "0.00s".to_owned()
    } else {
        format!("{val:+.2}s")
    }
}

fn lyrics_status_caption(lyrics: &Lyrics) -> Option<&'static str> {
    if lyrics.unsure {
        Some("Timing may be approximate — adjust below")
    } else if lyrics.borrowed {
        Some("Synced from studio recording")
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

fn vertical_thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .margin(2.0)
            .scroller_width(6.0),
    )
}

fn horizontal_divider<'a>(palette: Palette) -> Element<'a, UiMessage> {
    rule::horizontal(1.0)
        .style(move |_theme: &Theme| rule::Style {
            color: palette.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn vertical_divider<'a>(palette: Palette) -> Element<'a, UiMessage> {
    rule::vertical(1.0)
        .style(move |_theme: &Theme| rule::Style {
            color: palette.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn artwork_shadow(palette: Palette) -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.42 } else { 0.16 }),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    }
}

fn compact_row_action_btn<'a>(
    icon: Element<'a, UiMessage>,
    palette: Palette,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0))
        .padding(0.0)
        .style(theme::ghost_button_style(palette))
        .on_press_maybe(on_press)
        .into()
}

fn segmented_tab_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if palette.dark { 0.08 } else { 0.06 };
    let press_alpha = if palette.dark { 0.14 } else { 0.11 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        if active {
            let bg = match status {
                button::Status::Hovered => palette.accent_hover,
                button::Status::Pressed => palette.accent.scale_alpha(0.90),
                _ => palette.accent,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: palette.on_accent,
                border,
                ..button::Style::default()
            }
        } else {
            match status {
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(hover_alpha))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(press_alpha))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                _ => button::Style {
                    background: None,
                    text_color: palette.ink2,
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn inline_link_button_style(
    palette: Palette,
    rest_color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let text_color = match status {
            button::Status::Hovered | button::Status::Pressed => palette.ink,
            button::Status::Disabled => palette.ink3,
            button::Status::Active => rest_color,
        };
        button::Style {
            background: None,
            text_color,
            border: Border::default(),
            ..button::Style::default()
        }
    }
}

fn downloaded_badge_button_style(
    palette: Palette,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base_alpha = if palette.dark { 0.16 } else { 0.12 };
    let hover_alpha = if palette.dark { 0.24 } else { 0.18 };

    move |_theme, status| {
        let alpha = match status {
            button::Status::Hovered | button::Status::Pressed => hover_alpha,
            _ => base_alpha,
        };
        button::Style {
            background: Some(Background::Color(palette.success.scale_alpha(alpha))),
            text_color: palette.success,
            border: Border {
                color: palette.success.scale_alpha(0.35),
                width: 1.0,
                radius: 999.0.into(),
            },
            ..button::Style::default()
        }
    }
}

fn downloading_badge_button_style(
    palette: Palette,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base_alpha = if palette.dark { 0.16 } else { 0.12 };
    let hover_alpha = if palette.dark { 0.24 } else { 0.18 };

    move |_theme, status| {
        let alpha = match status {
            button::Status::Hovered | button::Status::Pressed => hover_alpha,
            _ => base_alpha,
        };
        button::Style {
            background: Some(Background::Color(palette.accent.scale_alpha(alpha))),
            text_color: palette.accent,
            border: Border {
                color: palette.accent.scale_alpha(0.35),
                width: 1.0,
                radius: 999.0.into(),
            },
            ..button::Style::default()
        }
    }
}

fn surface_card_button_style(
    palette: Palette,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border_color) = match status {
            button::Status::Hovered => (palette.raise, palette.border_strong),
            button::Status::Pressed => (palette.raise2, palette.border_strong),
            _ => (palette.surface, palette.border),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: palette.ink,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..button::Style::default()
        }
    }
}

fn queue_item_main_style(
    palette: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if palette.dark { 0.07 } else { 0.05 };
    let press_alpha = if palette.dark { 0.12 } else { 0.09 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        };
        let bg = if is_current {
            match status {
                button::Status::Hovered => Some(Background::Color(palette.ink.scale_alpha(0.04))),
                button::Status::Pressed => Some(Background::Color(palette.ink.scale_alpha(0.08))),
                _ => None,
            }
        } else {
            match status {
                button::Status::Hovered => {
                    Some(Background::Color(palette.ink.scale_alpha(hover_alpha)))
                }
                button::Status::Pressed => {
                    Some(Background::Color(palette.ink.scale_alpha(press_alpha)))
                }
                _ => None,
            }
        };

        button::Style {
            background: bg,
            text_color: palette.ink,
            border,
            ..button::Style::default()
        }
    }
}

fn sync_nudge_button_style(
    palette: Palette,
    highlighted: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = 8.0.into();
        if highlighted {
            let tint = if palette.dark { 0.18 } else { 0.14 };
            let hover_tint = if palette.dark { 0.26 } else { 0.20 };
            let alpha = match status {
                button::Status::Hovered | button::Status::Pressed => hover_tint,
                _ => tint,
            };
            button::Style {
                background: Some(Background::Color(palette.accent.scale_alpha(alpha))),
                text_color: palette.accent,
                border: Border {
                    color: palette.accent.scale_alpha(0.40),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            }
        } else {
            let (bg, border_color, fg) = match status {
                button::Status::Hovered => (palette.raise2, palette.border_strong, palette.ink),
                button::Status::Pressed => (palette.surface, palette.border_strong, palette.ink),
                button::Status::Disabled => (palette.surface, palette.border, palette.ink3),
                button::Status::Active => (palette.raise, palette.border, palette.ink2),
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: fg,
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            }
        }
    }
}

fn lyric_line_button_style(
    palette: Palette,
    base_color: Color,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = palette.ink.scale_alpha(if palette.dark { 0.06 } else { 0.05 });
    let press_bg = palette.ink.scale_alpha(if palette.dark { 0.11 } else { 0.09 });
    let selected_bg = palette
        .accent
        .scale_alpha(if palette.dark { 0.18 } else { 0.14 });
    let selected_hover_bg = palette
        .accent
        .scale_alpha(if palette.dark { 0.24 } else { 0.19 });

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        };

        if selected {
            let bg = match status {
                button::Status::Hovered | button::Status::Pressed => selected_hover_bg,
                _ => selected_bg,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            }
        } else {
            match status {
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(hover_bg)),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(press_bg)),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                _ => button::Style {
                    background: None,
                    text_color: base_color,
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use ytmusic_core::{Link, LyricLine, Page, PlaybackState, Thumbnail};

    fn sample_track() -> Track {
        Track {
            id: "vid123".to_owned(),
            title: "Midnight City Lights".to_owned(),
            author: "Neon Drift".to_owned(),
            artists: vec![Link {
                text: "Neon Drift".to_owned(),
                browse: Some(BrowseTarget {
                    id: "UCartist1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Afterglow".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_album1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            channel_id: Some("UCartist1".to_owned()),
            duration_seconds: 214,
            thumbnails: vec![Thumbnail {
                url: "https://example.invalid/cover.jpg".to_owned(),
                width: 544,
                height: 544,
            }],
            like_status: LikeStatus::Like,
            video_type: VideoType::MusicVideo,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: Some("PL123".to_owned()),
        }
    }

    #[test]
    fn pure_helpers_format_offset_codec_and_width_cleanly() {
        assert_eq!(clamp_panel_width(120.0), 290.0);
        assert_eq!(clamp_panel_width(344.0), 344.0);
        assert_eq!(clamp_panel_width(600.0), 440.0);
        assert_eq!(clamp_panel_width(f32::NAN), 344.0);

        assert_eq!(format_sync_offset(0.0), "0.00s");
        assert_eq!(format_sync_offset(-0.001), "0.00s");
        assert_eq!(format_sync_offset(0.5), "+0.50s");
        assert_eq!(format_sync_offset(-0.25), "-0.25s");

        assert_eq!(format_codec_label("opus"), "Opus");
        assert_eq!(format_codec_label("mp4a.40.2"), "AAC");
        assert_eq!(format_codec_label("flac"), "FLAC");

        assert_eq!(
            format_lyrics_source(Some("Musixmatch")).as_deref(),
            Some("Source: Musixmatch")
        );
        assert_eq!(
            format_lyrics_source(Some("Source: LyricFind")).as_deref(),
            Some("Source: LyricFind")
        );
        assert!(format_lyrics_source(Some("   ")).is_none());
    }

    #[test]
    fn stream_info_label_formats_remote_downloaded_and_video_states() {
        let track = sample_track();
        let mut state = UiState::default();
        state.player.stream_codec = Some("opus".to_owned());
        state.player.stream_bitrate_kbps = Some(160);
        assert_eq!(
            stream_info_label(&state, &track).as_deref(),
            Some("Opus · 160 kbps")
        );

        state.player.is_local = true;
        state.player.stream_bitrate_kbps = None;
        assert_eq!(
            stream_info_label(&state, &track).as_deref(),
            Some("Downloaded · Opus")
        );

        state.player.is_local = false;
        state.player.stream_codec = None;
        state.player.stream_video_quality = Some("1080p".to_owned());
        assert_eq!(stream_info_label(&state, &track).as_deref(), Some("1080p"));
    }

    #[test]
    fn side_panel_and_lyrics_view_build_across_all_tabs_and_themes() {
        let track = sample_track();

        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(theme::Seed::DEFAULT, dark),
                ..UiState::default()
            };

            // Empty states
            for tab in [
                PanelTab::Playing,
                PanelTab::Queue,
                PanelTab::Lyrics,
                PanelTab::Related,
            ] {
                state.config.appearance.panel_tab = tab;
                let _el = side_panel(&state);
            }

            // Populated playback, inline video, queue with automix, synced lyrics, and related
            state.player.track = Some(track.clone());
            state.player.state = PlaybackState::Playing;
            state.player.stream_codec = Some("opus".to_owned());
            state.player.stream_bitrate_kbps = Some(160);
            state.player.stream_video_quality = Some("1080p".to_owned());
            state.show_inline_video = true;
            state.video_frame = Some(VideoFrame {
                width: 4,
                height: 2,
                pts_secs: 1.0,
                rgba: Arc::from(vec![255_u8; 4 * 2 * 4]),
            });

            state.player.queue = vec![
                QueueItem {
                    track: track.clone(),
                    set_video_id: None,
                    counterpart_id: None,
                    is_automix: false,
                },
                QueueItem {
                    track: track.clone(),
                    set_video_id: None,
                    counterpart_id: None,
                    is_automix: true,
                },
            ];
            state.player.current_index = Some(0);

            state.lyrics.lyrics = Some(Lyrics {
                lines: vec![
                    LyricLine {
                        start_secs: 0.0,
                        end_secs: 4.0,
                        text: "City lights blur in the rain".to_owned(),
                    },
                    LyricLine {
                        start_secs: 4.0,
                        end_secs: 8.0,
                        text: "Driving past midnight again".to_owned(),
                    },
                ],
                plain: None,
                source: Some("LyricFind".to_owned()),
                borrowed: true,
                unsure: true,
            });
            state.lyrics.active_line = Some(1);
            state.lyrics.offset_secs = 0.5;
            state.lyrics.lining_up = true;

            state.related_page = Some(Page {
                header: None,
                chips: Vec::new(),
                sections: vec![
                    Section {
                        key: "songs".to_owned(),
                        title: Some("You might also like".to_owned()),
                        strapline: None,
                        text: None,
                        layout: SectionLayout::Tracks,
                        items: vec![item_from_track(&track)],
                        more: None,
                        continuation: None,
                    },
                    Section {
                        key: "bio".to_owned(),
                        title: Some("About the artist".to_owned()),
                        strapline: None,
                        text: Some("Synthwave duo from Bristol.".to_owned()),
                        layout: SectionLayout::Message,
                        items: Vec::new(),
                        more: None,
                        continuation: None,
                    },
                ],
                continuation: None,
            });

            for tab in [
                PanelTab::Playing,
                PanelTab::Queue,
                PanelTab::Lyrics,
                PanelTab::Related,
            ] {
                state.config.appearance.panel_tab = tab;
                let _el = side_panel(&state);
            }

            // Stage-sized forced-dark shared lyrics view
            let stage_palette = Palette::forced_dark(theme::Seed::DEFAULT);
            let _stage_lyrics =
                lyrics_lines_view(&state, stage_palette, true, "ytmusic-stage-lyrics-scroll");
        }
    }
}

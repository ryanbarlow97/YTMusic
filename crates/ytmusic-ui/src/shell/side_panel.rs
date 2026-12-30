//! Right-hand contextual side panel (`Playing`, `Up next`, `Lyrics`, `Related`)
//! and shared synced lyrics renderer for `ytmusic-ui`.
//!
//! Renders transparently inside the outer rounded glass pane supplied by the
//! main shell, using pure typographic tabs, borderless controls, generous
//! floating-dock scroll clearance, and color-only synced lyric transitions.

use iced::advanced::widget::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, hover, image, opaque, row, scrollable, space, text,
};
use iced::{
    Background, Border, Color, ContentFit, Element, Event, Length, Padding, Rectangle, Renderer,
    Shadow, Size, Theme, Vector, border, mouse,
};
use lucide_icons::iced as lc;
use ytmusic_audio::VideoFrame;
use ytmusic_core::{
    BrowseTarget, Item, ItemKind, LikeStatus, Lyrics, PanelTab, QueueItem, Route, Section,
    SectionLayout, Track, VideoType, WatchEndpoint, active_line_index, best_thumbnail, clock,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::widgets::cards::{self, CardActions};
use crate::widgets::media::{cover, cover_rect, empty_state, playing_bars, skeleton_rows};

/// Stable scrollable widget ID for the side-panel Lyrics viewport so smooth
/// active-line auto-scroll can target it reliably.
pub const LYRICS_SCROLLABLE_ID: &str = "ytmusic-side-lyrics-scroll";

const PANEL_MIN_WIDTH: f32 = 290.0;
const PANEL_MAX_WIDTH: f32 = 440.0;
const PANEL_DEFAULT_WIDTH: f32 = 344.0;
const PANEL_HEADER_HEIGHT: f32 = 56.0;
/// `calc(var(--dock) + 34px)` = `80px + 34px` so scrolled bottom rows never collide with PlayerDock.
const DOCK_SCROLL_CLEARANCE: f32 = 114.0;
/// `calc(var(--dock) + 24px)` = `80px + 24px` matching `LyricsView.vue`'s floating `.bar`.
const DOCK_TOOLBAR_CLEARANCE: f32 = 104.0;
const SIDE_LYRICS_FADE_START: f32 = 0.68;
const SIDE_LYRICS_FADE_END: f32 = 0.88;
const LARGE_LYRICS_TOP_FADE_END: f32 = 0.22;
const UNSURE_LYRICS_HINT: &str = "The video is not timed like the song these lyrics are from. Click the line you hear and the rest will follow.";
const QUEUE_ROW_HEIGHT: f32 = 60.0;
const QUEUE_CURRENT_ROW_HEIGHT: f32 = 64.0;
const RELATED_CARD_WIDTH: f32 = 136.0;
const UP_NEXT_PREVIEW_LIMIT: usize = 3;

// ---------------------------------------------------------------------------
// Public Entry Points
// ---------------------------------------------------------------------------

/// Renders the right-hand contextual side panel (`Playing`, `Up next`,
/// `Lyrics`, `Related`) transparently inside the shell's rounded glass pane,
/// with pure typographic tabs and a borderless close control.
pub fn side_panel<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let panel_width = clamp_panel_width(state.config.appearance.panel_width);

    let header = panel_header(state.config.appearance.panel_tab, panel_width, palette);

    let body: Element<'a, UiMessage> = match state.config.appearance.panel_tab {
        PanelTab::Playing => playing_tab(state, palette, panel_width),
        PanelTab::Queue => queue_tab(state, palette),
        PanelTab::Lyrics => lyrics_tab(state, palette),
        PanelTab::Related => related_tab(state, palette),
    };

    let content_col = column![
        header,
        container(body).width(Length::Fill).height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .spacing(0.0);

    container(content_col)
        .width(Length::Fixed(panel_width))
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(palette.ink),
            background: None,
            border: Border::default(),
            ..container::Style::default()
        })
        .into()
}

/// Shared synced & plain lyrics viewport reused by both the Side Panel
/// (`large = false`, 25px ExtraBold) and Fullscreen Stage (`large = true`, 34px
/// ExtraBold, 1.18 line height).
///
/// All styling derives strictly from the passed `palette` so callers such as
/// Stage can supply `Palette::forced_dark(...)`.
///
/// Active-line transitions change **only** text color (`palette.ink` vs
/// `palette.ink.scale_alpha(0.32)` dark / `0.44` light) while keeping font size,
/// weight, line height, and padding completely invariant — guaranteeing zero
/// layout jitter or scale bounce.
pub fn lyrics_lines_view<'a>(
    state: &'a UiState,
    palette: Palette,
    large: bool,
    scroll_id: &'static str,
) -> Element<'a, UiMessage> {
    let empty_lyrics_note = |msg: &'static str| -> Element<'a, UiMessage> {
        let size = if large { 20.0 } else { 15.0 };
        let pad = if large {
            Padding::from([24.0, 0.0])
        } else {
            Padding::from([12.0, 20.0])
        };
        container(
            text(msg)
                .size(size)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(pad)
        .into()
    };

    if state.player.track.is_none() {
        return empty_lyrics_note("Lyrics show up here once something plays.");
    }

    if state.lyrics.loading {
        return lyrics_loading_skeleton(palette, large);
    }

    let Some(lyrics) = state.lyrics.lyrics.as_ref() else {
        return empty_lyrics_note("There are no lyrics for this track.");
    };

    let has_synced = !lyrics.lines.is_empty();
    let plain_text = lyrics
        .plain
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if !has_synced && plain_text.is_none() {
        return empty_lyrics_note("There are no lyrics for this track.");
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

    let pad_x = if large { 16.0 } else { 20.0 };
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
            right: pad_x,
            bottom: 8.0,
            left: pad_x,
        });
    let mut has_banner = false;

    let show_unsure_hint = has_synced
        && (lyrics_status_caption(lyrics, state.lyrics.offset_secs).is_some()
            || state.lyrics.lining_up);

    if show_unsure_hint {
        has_banner = true;
        top_banners = top_banners.push(lyrics_hint_banner(
            UNSURE_LYRICS_HINT,
            state.lyrics.lining_up,
            large,
            palette,
        ));
    } else if state.lyrics.card_picker_open {
        has_banner = true;
        top_banners = top_banners.push(card_picker_banner(
            state.lyrics.card_selected_lines.len(),
            state.lyrics.card_exporting,
            palette,
        ));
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

    // Zero-width hidden scrollbar + `clip(true)` wrapper so `SideLyricsFadeLine`
    // always receives the exact visible lyrics viewport rectangle even on short
    // lyrics, producing a seam-free per-line bottom fade over the glass pane.
    let viewport = container(
        scrollable(scroll_body)
            .id(scroll_id)
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(hidden_vertical_scrollbar())
            .style(hidden_scrollable_style(palette))
            .on_scroll(|vp| UiMessage::LyricsScrolled(vp.absolute_offset().y)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true);

    root.push(viewport).into()
}

// ---------------------------------------------------------------------------
// Header: Pure Typographic Tabs + Borderless Close Control
// ---------------------------------------------------------------------------

fn panel_header<'a>(
    active_tab: PanelTab,
    panel_width: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let tabs = [
        (PanelTab::Playing, "Playing"),
        (PanelTab::Queue, "Up next"),
        (PanelTab::Lyrics, "Lyrics"),
        (PanelTab::Related, "Related"),
    ];

    let tab_spacing = if panel_width >= 330.0 { 16.0 } else { 10.0 };
    let pad_left = if panel_width >= 330.0 { 18.0 } else { 14.0 };

    let mut tabs_row = Row::with_capacity(tabs.len())
        .spacing(tab_spacing)
        .align_y(Vertical::Center);

    for (tab, label) in tabs {
        let is_active = tab == active_tab;
        let tab_label = text(label)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None);

        let tab_btn = button(tab_label)
            .padding([6.0, 0.0])
            .style(typographic_tab_style(palette, is_active))
            .on_press(UiMessage::SelectPanelTab(tab));

        tabs_row = tabs_row.push(tab_btn);
    }

    let close_btn = borderless_icon_button(
        lc::icon_x().size(16.0).into(),
        36.0,
        false,
        palette,
        Some(UiMessage::ToggleSidePanel),
    );

    container(
        row![tabs_row, space::horizontal(), close_btn]
            .spacing(8.0)
            .align_y(Vertical::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(PANEL_HEADER_HEIGHT))
    .align_y(Vertical::Center)
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: pad_left,
    })
    .into()
}

// ---------------------------------------------------------------------------
// Tab 1: Playing (Open, Borderless Sleeve + Metadata + Actions + Up Next)
// ---------------------------------------------------------------------------

fn playing_tab<'a>(
    state: &'a UiState,
    palette: Palette,
    panel_width: f32,
) -> Element<'a, UiMessage> {
    let Some(track) = state.player.track.as_ref() else {
        return empty_state(
            icons::music(26.0, palette.ink3),
            "Nothing playing yet",
            "Play something and its sleeve, lyrics and what comes next show up here.",
            None,
            palette,
        );
    };

    const PAD_X: f32 = 16.0;
    const SLEEVE_RADIUS: f32 = 14.0;
    let content_w = (panel_width - PAD_X * 2.0).max(200.0);

    // 1. Full-width square sleeve (14px radius, --shadow-sleeve elevation, opens Stage on click)
    //    or 16:9 live video / widescreen music video frame.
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
            .border_radius(border::radius(SLEEVE_RADIUS));

        container(video_img)
            .width(Length::Fixed(video_w))
            .height(Length::Fixed(video_h))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::BLACK)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(SLEEVE_RADIUS),
                },
                shadow: sleeve_shadow(palette),
                ..container::Style::default()
            })
            .into()
    } else {
        let cover_url = track_cover_url(track, &state.images, 544);
        let is_wide = is_wide_thumbnail(track);
        let (art_w, art_h, art): (f32, f32, Element<'a, UiMessage>) = if is_wide {
            let h = (content_w * 9.0 / 16.0).round().max(112.0);
            (
                content_w,
                h,
                cover_rect(
                    cover_url,
                    content_w,
                    h,
                    SLEEVE_RADIUS,
                    &state.images,
                    palette,
                ),
            )
        } else {
            (
                content_w,
                content_w,
                cover(
                    cover_url,
                    content_w,
                    SLEEVE_RADIUS,
                    false,
                    &state.images,
                    palette,
                ),
            )
        };

        button(art)
            .width(Length::Fixed(art_w))
            .height(Length::Fixed(art_h))
            .padding(0.0)
            .style(sleeve_button_style(palette, SLEEVE_RADIUS))
            .on_press(UiMessage::OpenStage(true))
            .into()
    };

    let media_centered = container(media_stage)
        .width(Length::Fill)
        .align_x(Horizontal::Center);

    // 2. Exact `NowPlaying.vue` `.titles` row (title + artist links on left, clean borderless
    //    action icons on right) paired with compact album, quality, and understated utility controls.
    let title_size = if track.title.chars().count() > 28 {
        19.0
    } else {
        22.0
    };
    let title_text = text(track.title.as_str())
        .size(title_size)
        .font(FONT_EXTRABOLD)
        .line_height(1.16_f32)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph);

    let title_el: Element<'a, UiMessage> =
        if let Some(target) = track.album.as_ref().and_then(|a| a.browse.as_ref()) {
            button(title_text)
                .padding(0.0)
                .style(title_link_button_style(palette))
                .on_press(UiMessage::OpenBrowse(target.clone()))
                .into()
        } else {
            title_text.color(palette.ink).into()
        };

    let mut words_col = Column::new()
        .width(Length::Fill)
        .spacing(2.0)
        .push(title_el);

    if let Some(artists_el) = clickable_artists_row(track, palette) {
        words_col = words_col.push(artists_el);
    }

    let has_video_toggle = state.player.stream_video_quality.is_some()
        || state.video_frame.is_some()
        || track.video_type == VideoType::MusicVideo
        || state.show_inline_video;

    let titles_row = row![
        words_col,
        playing_title_actions(state, track, has_video_toggle, palette),
    ]
    .spacing(6.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    let mut meta_block = Column::new()
        .width(Length::Fill)
        .spacing(4.0)
        .push(titles_row);

    if let Some(album_el) = clickable_album_row(track, palette) {
        meta_block = meta_block.push(album_el);
    }

    meta_block = meta_block.push(playing_utility_row(state, track, palette));

    let mut body = Column::new()
        .width(Length::Fill)
        .spacing(14.0)
        .padding(Padding {
            top: 0.0,
            right: PAD_X,
            bottom: DOCK_SCROLL_CLEARANCE,
            left: PAD_X,
        })
        .push(media_centered)
        .push(meta_block);

    // 3. Soft borderless `Next up` preview card matching `NowPlaying.vue`'s `.card` section.
    let upcoming = upcoming_queue_items(state, UP_NEXT_PREVIEW_LIMIT);
    if !upcoming.is_empty() {
        body = body.push(up_next_preview_section(&upcoming, &state.images, palette));
    }

    scrollable(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_auto_hide_scrollbar())
        .style(auto_hide_scrollable_style(palette))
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
                        .size(14.5)
                        .font(FONT_MEDIUM)
                        .color(palette.ink3)
                        .shaping(text::Shaping::Auto),
                );
            }

            if let Some(target) = artist.browse.as_ref() {
                links = links.push(
                    button(
                        text(artist.text.as_str())
                            .size(14.5)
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
                        .size(14.5)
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
                    .size(14.5)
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
                .size(14.5)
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
                .size(13.0)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([1.0, 0.0])
        .style(inline_link_button_style(palette, palette.ink2))
        .on_press(UiMessage::OpenBrowse(target.clone()))
        .into()
    } else {
        text(label)
            .size(13.0)
            .color(palette.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .into()
    };

    Some(
        row![icons::disc(12.5, palette.ink3), album_el]
            .spacing(5.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .into(),
    )
}

fn playing_title_actions<'a>(
    state: &'a UiState,
    track: &'a Track,
    has_video_toggle: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let like_status = state.effective_like(&track.id, track.like_status);
    let is_liked = like_status == LikeStatus::Like;

    let mut actions = Row::new().spacing(2.0).align_y(Vertical::Center);

    if has_video_toggle {
        let showing_video = state.show_inline_video;
        actions = actions.push(borderless_icon_button(
            lc::icon_video().size(19.0).into(),
            36.0,
            showing_video,
            palette,
            Some(UiMessage::ToggleInlineVideo),
        ));
    }

    let heart_btn = borderless_icon_button(
        lc::icon_heart().size(19.0).into(),
        36.0,
        is_liked,
        palette,
        Some(UiMessage::ToggleLikeCurrent),
    );

    let add_playlist_btn = borderless_icon_button(
        lc::icon_list_plus().size(18.0).into(),
        36.0,
        false,
        palette,
        Some(UiMessage::OpenAddToPlaylistModal {
            video_id: track.id.clone(),
            title: track.title.clone(),
        }),
    );

    actions.push(heart_btn).push(add_playlist_btn).into()
}

fn playing_utility_row<'a>(
    state: &'a UiState,
    track: &'a Track,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut utility = Row::new()
        .spacing(4.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    if let Some(info_label) = stream_info_label(state, track) {
        utility = utility.push(
            text(info_label)
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    utility = utility.push(space::horizontal());

    if state.is_track_downloaded(&track.id) {
        // Sleek, borderless, understated inline badge matching NowPlaying's calm restraint
        // (transparent at rest, soft hover wash, zero pill outline or saturated green box).
        let downloaded_btn = button(
            row![
                lc::icon_circle_check().size(13.0),
                text("Downloaded")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Vertical::Center)
            .height(Length::Fill),
        )
        .height(Length::Fixed(26.0))
        .padding([0.0, 6.0])
        .style(understated_badge_button_style(palette, false))
        .on_press(UiMessage::Navigate(Route::Downloads {
            collection_id: None,
        }));
        utility = utility.push(downloaded_btn);
    } else if let Some(progress) = state.track_download_progress(&track.id) {
        let progress_btn = button(
            row![
                lc::icon_download().size(13.0),
                text(format!("{}%", progress.min(100)))
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Vertical::Center)
            .height(Length::Fill),
        )
        .height(Length::Fixed(26.0))
        .padding([0.0, 6.0])
        .style(understated_badge_button_style(palette, true))
        .on_press(UiMessage::CancelDownloadTrack(track.id.clone()));
        utility = utility.push(progress_btn);
    } else if !track.is_live {
        utility = utility.push(borderless_icon_button(
            lc::icon_circle_arrow_down().size(15.5).into(),
            28.0,
            false,
            palette,
            Some(UiMessage::DownloadTrack(item_from_track(track))),
        ));
    }

    let stage_btn = borderless_icon_button(
        lc::icon_maximize_2().size(14.0).into(),
        28.0,
        false,
        palette,
        Some(UiMessage::OpenStage(true)),
    );

    utility.push(stage_btn).into()
}

fn upcoming_queue_items(state: &UiState, limit: usize) -> Vec<(usize, &QueueItem)> {
    let start_idx = state.player.current_index.map_or(0, |cur| cur + 1);
    if start_idx >= state.player.queue.len() {
        return Vec::new();
    }
    state.player.queue[start_idx..]
        .iter()
        .enumerate()
        .take(limit)
        .map(|(offset, item)| (start_idx + offset, item))
        .collect()
}

fn up_next_preview_section<'a>(
    upcoming: &[(usize, &'a QueueItem)],
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let header_row = row![
        text("Next up")
            .size(15.0)
            .font(FONT_BOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        button(
            text("Open queue")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .padding([2.0, 0.0])
        .style(inline_link_button_style(palette, palette.ink2))
        .on_press(UiMessage::SelectPanelTab(PanelTab::Queue)),
    ]
    .spacing(8.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    let mut rows = Column::with_capacity(upcoming.len())
        .spacing(2.0)
        .width(Length::Fill);

    for &(abs_idx, item) in upcoming {
        let thumb = cover(
            track_cover_url(&item.track, images, 96),
            44.0,
            8.0,
            false,
            images,
            palette,
        );
        let artist = display_track_artists(&item.track);

        let info_col = column![
            container(
                text(item.track.title.as_str())
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .line_height(1.2)
                    .color(palette.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            container(
                text(artist)
                    .size(12.5)
                    .line_height(1.2)
                    .color(palette.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        ]
        .spacing(2.0)
        .width(Length::Fill);

        let mut row_line = Row::new()
            .spacing(12.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .push(thumb)
            .push(info_col);

        if item.track.duration_seconds > 0 {
            row_line = row_line.push(
                text(clock(f64::from(item.track.duration_seconds)))
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink3)
                    .wrapping(text::Wrapping::None),
            );
        }

        let preview_btn = button(row_line)
            .width(Length::Fill)
            .padding([5.0, 6.0])
            .style(borderless_row_button_style(palette, false))
            .on_press(UiMessage::PlayQueueIndex(abs_idx));

        rows = rows.push(preview_btn);
    }

    let card_bg = palette
        .ink
        .scale_alpha(if palette.dark { 0.065 } else { 0.05 });

    container(
        column![
            container(header_row).padding(Padding {
                top: 0.0,
                right: 6.0,
                bottom: 6.0,
                left: 6.0,
            }),
            rows,
        ]
        .spacing(0.0)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 12.0,
        right: 10.0,
        bottom: 8.0,
        left: 10.0,
    })
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(card_bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

// ---------------------------------------------------------------------------
// Tab 2: Up Next / Queue (Borderless 60px Rows + Subtle Autoplay Section)
// ---------------------------------------------------------------------------

fn queue_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    if state.player.queue.is_empty() {
        return empty_state(
            icons::list_music(26.0, palette.ink3),
            "Queue is empty",
            "Play something and the tracks after it line up here. Right click any track to add it.",
            None,
            palette,
        );
    }

    let queue = &state.player.queue;
    let total = queue.len();
    let current_idx = state.player.current_index.filter(|&i| i < total);
    let upcoming_count = count_upcoming_tracks(state);

    let (manual_upcoming_count, manual_upcoming_secs) =
        count_manual_upcoming_stats(queue, current_idx);

    let mut list = Column::with_capacity(total + 2)
        .spacing(2.0)
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: DOCK_SCROLL_CLEARANCE,
            left: 8.0,
        });

    let mut shown_next_header = false;
    let mut shown_autoplay_header = false;
    let phase = state.anim_time * 4.0;
    let is_playing = state.is_playing();

    if current_idx.is_none() {
        shown_next_header = true;
        let all_secs: u64 = queue
            .iter()
            .map(|q| u64::from(q.track.duration_seconds))
            .sum();
        list = list.push(queue_section_header(
            "Next in the queue",
            total,
            all_secs,
            upcoming_count > 0,
            false,
            palette,
        ));
    }

    for (idx, q_item) in queue.iter().enumerate() {
        let is_current = current_idx == Some(idx);
        let is_past = current_idx.is_some_and(|cur| idx < cur);
        let is_first_upcoming = current_idx.is_some_and(|cur| idx == cur + 1);

        if is_first_upcoming && !q_item.is_automix && !shown_next_header {
            shown_next_header = true;
            list = list.push(queue_section_header(
                "Next in the queue",
                manual_upcoming_count,
                manual_upcoming_secs,
                upcoming_count > 0,
                true,
                palette,
            ));
        }

        if q_item.is_automix && !shown_autoplay_header {
            shown_autoplay_header = true;
            let show_clear_here = !shown_next_header && upcoming_count > 0;
            list = list.push(autoplay_section_header(palette, show_clear_here));
        }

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

    scrollable(list)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_auto_hide_scrollbar())
        .style(auto_hide_scrollable_style(palette))
        .into()
}

fn queue_section_header<'a>(
    title: &'static str,
    track_count: usize,
    total_secs: u64,
    show_clear: bool,
    top_gap: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let meta = format_queue_meta(track_count, total_secs);

    let mut label_col = Column::new().spacing(2.0).width(Length::Fill).push(
        text(title)
            .size(15.0)
            .font(FONT_BOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::None),
    );

    if !meta.is_empty() {
        label_col = label_col.push(
            text(meta)
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.ink3)
                .wrapping(text::Wrapping::None),
        );
    }

    let mut header_row = Row::new()
        .spacing(8.0)
        .align_y(Vertical::Bottom)
        .width(Length::Fill)
        .push(label_col);

    if show_clear {
        let clear_btn = borderless_icon_button(
            lc::icon_trash_2().size(15.5).into(),
            28.0,
            false,
            palette,
            Some(UiMessage::QueueClearUpcoming),
        );

        header_row = header_row.push(clear_btn);
    }

    container(header_row)
        .width(Length::Fill)
        .padding(Padding {
            top: if top_gap { 20.0 } else { 4.0 },
            right: 6.0,
            bottom: 8.0,
            left: 8.0,
        })
        .into()
}

fn autoplay_section_header<'a>(palette: Palette, show_clear: bool) -> Element<'a, UiMessage> {
    let mut header_row = Row::new()
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(
            text("Playing after the queue")
                .size(15.0)
                .font(FONT_BOLD)
                .color(palette.ink)
                .wrapping(text::Wrapping::None),
        )
        .push(space::horizontal());

    if show_clear {
        header_row = header_row.push(borderless_icon_button(
            lc::icon_trash_2().size(15.5).into(),
            28.0,
            false,
            palette,
            Some(UiMessage::QueueClearUpcoming),
        ));
    }

    container(header_row)
        .width(Length::Fill)
        .padding(Padding {
            top: 22.0,
            right: 6.0,
            bottom: 8.0,
            left: 8.0,
        })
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
    let row_height = if is_current {
        QUEUE_CURRENT_ROW_HEIGHT
    } else {
        QUEUE_ROW_HEIGHT
    };

    let thumb = cover(
        track_cover_url(&q_item.track, images, 96),
        44.0,
        8.0,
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

    let title_el = container(
        text(q_item.track.title.as_str())
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.2)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let artist_text = display_track_artists(&q_item.track);
    let artist_color = if is_past { palette.ink3 } else { palette.ink2 };

    let artist_el = container(
        text(artist_text)
            .size(13.0)
            .line_height(1.2)
            .color(artist_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let meta_col = column![title_el, artist_el]
        .spacing(2.0)
        .width(Length::Fill);

    let mut content_row = Row::new()
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .push(thumb)
        .push(meta_col);

    if is_current {
        content_row = content_row.push(playing_bars(phase, is_playing, palette.accent, 14.0));
    } else if q_item.track.duration_seconds > 0 {
        content_row = content_row.push(
            text(clock(f64::from(q_item.track.duration_seconds)))
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(palette.ink3)
                .wrapping(text::Wrapping::None),
        );
    }

    let base_row = button(content_row)
        .width(Length::Fill)
        .height(Length::Fixed(row_height))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 8.0,
        })
        .clip(true)
        .style(borderless_row_button_style(palette, is_current))
        .on_press(UiMessage::PlayQueueIndex(idx));

    let can_up = idx > 0;
    let can_down = idx + 1 < total;

    let up_btn = compact_row_action_btn(
        lc::icon_chevron_up().size(12.5).into(),
        palette,
        can_up.then_some(UiMessage::QueueMoveItem {
            from: idx,
            to: idx.saturating_sub(1),
        }),
    );

    let down_btn = compact_row_action_btn(
        lc::icon_chevron_down().size(12.5).into(),
        palette,
        can_down.then_some(UiMessage::QueueMoveItem {
            from: idx,
            to: idx + 1,
        }),
    );

    let remove_btn = compact_row_action_btn(
        lc::icon_x().size(12.5).into(),
        palette,
        Some(UiMessage::QueueRemoveIndex(idx)),
    );

    let actions_pill = container(
        row![up_btn, down_btn, remove_btn]
            .spacing(2.0)
            .align_y(Vertical::Center),
    )
    .padding([3.0, 4.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(palette.raise.scale_alpha(0.94))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    });

    let actions_overlay = container(actions_pill)
        .width(Length::Fill)
        .height(Length::Fixed(row_height))
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 0.0,
        });

    hover(base_row, actions_overlay)
}

// ---------------------------------------------------------------------------
// Tab 3: Lyrics (Color-Only Synced Lines + Minimal Frosted Bottom Toolbar)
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

    // Hover-only frosted `Sync` + `Make a card` floating toolbar pinned at
    // `right: 16px, bottom: 104px` (`calc(var(--dock) + 24px)`), matching
    // `LyricsView.vue`'s `.lyrics-wrap:hover .bar` (completely invisible at rest).
    if show_toolbar {
        let floating_bar = container(opaque(lyrics_sync_toolbar(state, palette, has_synced)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(Padding {
                top: 0.0,
                right: 16.0,
                bottom: DOCK_TOOLBAR_CLEARANCE,
                left: 16.0,
            });

        hover(viewport, floating_bar)
    } else {
        viewport.into()
    }
}

fn lyrics_sync_toolbar<'a>(
    state: &'a UiState,
    palette: Palette,
    has_synced: bool,
) -> Element<'a, UiMessage> {
    let mut bar_row = Row::new().spacing(8.0).align_y(Vertical::Center);

    if has_synced {
        let offset_active = state.lyrics.offset_secs.abs() >= 0.005;
        let offset_label = sync_pill_label(state.lyrics.offset_secs);
        let lining_up = state.lyrics.lining_up;

        let minus_btn = button(container(lc::icon_minus().size(13.5)).center(Length::Fill))
            .width(Length::Fixed(26.0))
            .height(Length::Fixed(28.0))
            .padding(0.0)
            .style(sync_inner_button_style(palette, false))
            .on_press(UiMessage::LyricsNudgeOffset(-0.25));

        let readout_btn = button(
            container(
                text(offset_label)
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(28.0))
        .padding([0.0, 6.0])
        .style(sync_inner_button_style(palette, offset_active))
        .on_press(if offset_active {
            UiMessage::LyricsResetOffset
        } else {
            UiMessage::LyricsToggleLineUp
        });

        let plus_btn = button(container(lc::icon_plus().size(13.5)).center(Length::Fill))
            .width(Length::Fixed(26.0))
            .height(Length::Fixed(28.0))
            .padding(0.0)
            .style(sync_inner_button_style(palette, false))
            .on_press(UiMessage::LyricsNudgeOffset(0.25));

        let line_up_btn = button(container(lc::icon_ear().size(13.5)).center(Length::Fill))
            .width(Length::Fixed(26.0))
            .height(Length::Fixed(28.0))
            .padding(0.0)
            .style(sync_inner_button_style(palette, lining_up))
            .on_press(UiMessage::LyricsToggleLineUp);

        let sync_pill = container(
            row![minus_btn, readout_btn, plus_btn, line_up_btn]
                .spacing(1.0)
                .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 4.0])
        .align_y(Vertical::Center)
        .style(move |_theme: &Theme| frosted_pill_container_style(palette));

        bar_row = bar_row.push(sync_pill);
    }

    let card_open = state.lyrics.card_picker_open;

    let make_card_btn = button(
        row![
            lc::icon_quote().size(15.0),
            text("Make a card")
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Vertical::Center)
        .height(Length::Fill),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 14.0])
    .style(make_card_pill_style(palette, card_open))
    .on_press(UiMessage::LyricsToggleCardPicker);

    bar_row.push(make_card_btn).into()
}

fn synced_lyrics_list<'a>(
    state: &'a UiState,
    lyrics: &'a Lyrics,
    active_idx: Option<usize>,
    palette: Palette,
    large: bool,
) -> Element<'a, UiMessage> {
    let font_size = if large { 34.0 } else { 25.0 };
    let line_font = FONT_EXTRABOLD;
    let pad_left = if large { 8.0 } else { 20.0 };
    let pad_right = if large { 16.0 } else { 20.0 };
    let pad_top = if large { 84.0 } else { 8.0 };
    let pad_bottom = if large { 360.0 } else { 340.0 };
    let btn_pad = [9.0, 0.0];

    // Exact `LyricsView.vue` color-only contrast:
    // dark / large: ink @ 0.32 -> hover 0.70 -> active 1.0
    // light side panel: ink @ 0.44 -> hover 0.78 -> active 1.0
    let inactive_alpha = if !palette.dark && !large { 0.44 } else { 0.32 };
    let hover_alpha = if !palette.dark && !large { 0.78 } else { 0.70 };
    let inactive_color = palette.ink.scale_alpha(inactive_alpha);
    let hover_inactive_color = palette.ink.scale_alpha(hover_alpha);

    let mut lines_col = Column::with_capacity(lyrics.lines.len() + 1)
        .width(Length::Fill)
        .spacing(0.0)
        .padding(Padding {
            top: pad_top,
            right: pad_right,
            bottom: pad_bottom,
            left: pad_left,
        });

    let card_picker = state.lyrics.card_picker_open;
    let needs_line_up = lyrics.unsure && state.lyrics.offset_secs.abs() < 0.005;
    let lining_up = state.lyrics.lining_up || needs_line_up;
    let unsure_color = palette.ink.scale_alpha(0.86);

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
                palette.ink
            } else {
                inactive_color
            }
        } else if needs_line_up {
            unsure_color
        } else if is_active {
            palette.ink
        } else {
            inactive_color
        };

        // Pure color-only active transition: identical font size (25px / 34px),
        // ExtraBold weight, 1.18 line height, and 9px 0 padding across all lines,
        // faded cleanly per-line at the bottom viewport edge by `SideLyricsFadeLine`.
        let line_el = text(display_text)
            .size(font_size)
            .font(line_font)
            .line_height(1.18_f32)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill);

        let faded_line: Element<'a, UiMessage> =
            SideLyricsFadeLine::new(line_el, large, None).into();

        let line_btn = button(faded_line)
            .width(Length::Fill)
            .padding(btn_pad)
            .style(lyric_line_button_style(
                palette,
                base_color,
                hover_inactive_color,
                is_active && !card_picker,
                is_selected,
                lining_up && !card_picker,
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
            SideLyricsFadeLine::new(source_text, large, Some(palette.ink3)).into();
        lines_col = lines_col.push(container(faded_source).padding(Padding {
            top: 24.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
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
    let font_size = if large { 22.0 } else { 16.0 };
    let pad_left = if large { 8.0 } else { 20.0 };
    let pad_right = if large { 16.0 } else { 20.0 };
    let pad_top = if large { 84.0 } else { 8.0 };
    let pad_bottom = if large { 320.0 } else { 260.0 };
    let card_picker = state.lyrics.card_picker_open;

    let mut col = Column::new()
        .width(Length::Fill)
        .spacing(if card_picker {
            if large { 10.0 } else { 6.0 }
        } else if large {
            6.0
        } else {
            2.0
        })
        .padding(Padding {
            top: pad_top,
            right: pad_right,
            bottom: pad_bottom,
            left: pad_left,
        });

    let unselected_color = palette.ink.scale_alpha(0.55);
    let hover_color = palette.ink.scale_alpha(0.82);

    for (idx, raw_line) in plain.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            col = col.push(space().height(Length::Fixed(if large { 14.0 } else { 10.0 })));
            continue;
        }

        let raw_text = text(trimmed)
            .size(font_size)
            .font(FONT_MEDIUM)
            .line_height(1.65_f32)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill);

        if card_picker {
            let is_selected = state.lyrics.card_selected_lines.contains(&idx);
            let base_color = if is_selected {
                palette.ink
            } else {
                unselected_color
            };
            let faded: Element<'a, UiMessage> =
                SideLyricsFadeLine::new(raw_text, large, None).into();
            let line_btn = button(faded)
                .width(Length::Fill)
                .padding([3.0, 6.0])
                .style(lyric_line_button_style(
                    palette,
                    base_color,
                    hover_color,
                    false,
                    is_selected,
                    false,
                ))
                .on_press(UiMessage::LyricsToggleCardLine(idx));

            col = col.push(line_btn);
        } else {
            let faded: Element<'a, UiMessage> =
                SideLyricsFadeLine::new(raw_text, large, Some(palette.ink)).into();
            col = col.push(faded);
        }
    }

    if let Some(attribution) = format_lyrics_source(lyrics.source.as_deref()) {
        let source_text = text(attribution)
            .size(13.0)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph);
        let faded_source: Element<'a, UiMessage> =
            SideLyricsFadeLine::new(source_text, large, Some(palette.ink3)).into();
        col = col.push(container(faded_source).padding(Padding {
            top: 24.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    col.into()
}

fn lyrics_hint_banner<'a>(
    caption: &'static str,
    dismissible: bool,
    large: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    // Matches `LyricsView.vue`'s `.hint` rounded banner for unsure / manual line-up lyrics.
    let hint_text = text(caption)
        .size(if large { 15.0 } else { 13.0 })
        .line_height(1.38_f32)
        .color(palette.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill);

    let content: Element<'a, UiMessage> = if dismissible {
        row![
            hint_text,
            borderless_icon_button(
                lc::icon_x().size(13.0).into(),
                26.0,
                false,
                palette,
                Some(UiMessage::LyricsToggleLineUp),
            ),
        ]
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .into()
    } else {
        hint_text.into()
    };

    let mut box_el = container(content)
        .width(Length::Fill)
        .padding([12.0, 14.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        });

    if large {
        box_el = box_el.max_width(520.0);
    }

    box_el.into()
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
    .padding([5.0, 11.0])
    .style(theme::accent_button_style(palette))
    .on_press_maybe(can_export.then_some(UiMessage::LyricsExportCardPng));

    let cancel_btn = borderless_icon_button(
        lc::icon_x().size(13.0).into(),
        26.0,
        false,
        palette,
        Some(UiMessage::LyricsToggleCardPicker),
    );

    container(
        row![
            text(prompt_label)
                .size(12.5)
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
    .padding([10.0, 12.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.14))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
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
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .height(Length::Fill),
        )
        .height(Length::Fixed(32.0))
        .padding([0.0, 14.0])
        .style(frosted_pill_button_style(palette))
        .on_press(UiMessage::LyricsReturnToActive),
    )
    .width(Length::Fill)
    .align_x(Horizontal::Center)
    .into()
}

fn lyrics_loading_skeleton<'a>(palette: Palette, large: bool) -> Element<'a, UiMessage> {
    const LINE_PORTIONS: [u16; 8] = [76, 58, 86, 48, 72, 82, 54, 66];
    let bar_h = if large { 30.0 } else { 22.0 };
    let gap = if large { 22.0 } else { 18.0 };
    let pad_x = if large { 16.0 } else { 20.0 };

    let mut col = Column::with_capacity(LINE_PORTIONS.len())
        .width(Length::Fill)
        .spacing(gap)
        .padding(Padding {
            top: if large { 48.0 } else { 16.0 },
            right: pad_x,
            bottom: DOCK_SCROLL_CLEARANCE,
            left: pad_x,
        });

    for (i, &portion) in LINE_PORTIONS.iter().enumerate() {
        let fill = if i == 1 {
            palette.ink.scale_alpha(0.16)
        } else {
            palette.ink.scale_alpha(0.08)
        };
        let bar = container(space())
            .width(Length::FillPortion(portion))
            .height(Length::Fixed(bar_h))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 8.0.into(),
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

// ---------------------------------------------------------------------------
// Tab 4: Related
// ---------------------------------------------------------------------------

fn related_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    if state.related_loading && state.related_page.is_none() {
        return container(skeleton_rows(6, palette))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 8.0,
                right: 12.0,
                bottom: DOCK_SCROLL_CLEARANCE,
                left: 12.0,
            })
            .into();
    }

    let Some(page) = state.related_page.as_ref() else {
        if state.player.track.is_none() {
            return empty_state(
                icons::compass(26.0, palette.ink3),
                "Nothing playing yet",
                "Music like the current track shows up here.",
                None,
                palette,
            );
        }
        return empty_state(
            icons::compass(26.0, palette.ink3),
            "No related music yet",
            "Nothing related was found for this track.",
            None,
            palette,
        );
    };

    let visible_sections: Vec<&Section> = page
        .sections
        .iter()
        .filter(|s| {
            !s.items.is_empty() || s.text.as_deref().is_some_and(|txt| !txt.trim().is_empty())
        })
        .collect();

    if visible_sections.is_empty() {
        return empty_state(
            icons::compass(26.0, palette.ink3),
            "No related music yet",
            "Nothing related was found for this track.",
            None,
            palette,
        );
    }

    let mut sections_col = Column::with_capacity(visible_sections.len())
        .width(Length::Fill)
        .spacing(28.0)
        .padding(Padding {
            top: 4.0,
            right: 12.0,
            bottom: DOCK_SCROLL_CLEARANCE,
            left: 12.0,
        });

    for section in visible_sections {
        sections_col = sections_col.push(related_section(state, section, palette));
    }

    scrollable(sections_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(vertical_auto_hide_scrollbar())
        .style(auto_hide_scrollable_style(palette))
        .into()
}

fn related_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new().width(Length::Fill).spacing(8.0);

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
                    .size(17.0)
                    .font(FONT_EXTRABOLD)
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
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                    icons::chevron_right(13.0, palette.ink3),
                ]
                .spacing(3.0)
                .align_y(Vertical::Center),
            )
            .padding([4.0, 6.0])
            .style(subtle_text_action_style(palette))
            .on_press(UiMessage::OpenBrowse(more_target.clone()));

            header_row = header_row.push(more_btn);
        }

        col = col.push(container(header_row).padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 6.0,
        }));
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
                        .size(13.0)
                        .line_height(1.5_f32)
                        .color(palette.ink2)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .width(Length::Fill),
                )
                .width(Length::Fill)
                .padding([12.0, 14.0])
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.06))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 12.0.into(),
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
        .spacing(2.0)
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
            44.0,
            8.0,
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
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .line_height(1.2)
                .color(title_color)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true);

        let subtitle = related_item_subtitle(item);
        let sub_text = container(
            text(subtitle)
                .size(12.5)
                .line_height(1.2)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true);

        let meta_col = column![title_text, sub_text]
            .spacing(2.0)
            .width(Length::Fill);

        let mut content_row = Row::new()
            .spacing(12.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .height(Length::Fill)
            .push(thumb)
            .push(meta_col);

        if is_current {
            content_row = content_row.push(playing_bars(phase, is_playing, palette.accent, 14.0));
        } else if let Some(dur) = item
            .duration
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            content_row = content_row.push(
                text(dur)
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink3)
                    .wrapping(text::Wrapping::None),
            );
        }

        let row_btn = button(content_row)
            .width(Length::Fill)
            .height(Length::Fixed(QUEUE_ROW_HEIGHT))
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 8.0,
            })
            .clip(true)
            .style(borderless_row_button_style(palette, is_current))
            .on_press_maybe(
                (!item.unavailable)
                    .then(|| related_item_primary_action(item, &section.items))
                    .flatten(),
            );

        let row_el: Element<'a, UiMessage> = if item.kind.is_playable_track() && !item.unavailable {
            let add_pill = container(compact_row_action_btn(
                lc::icon_plus().size(13.0).into(),
                palette,
                Some(UiMessage::AddToQueueItem(item.clone())),
            ))
            .padding(3.0)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.raise.scale_alpha(0.94))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 14.0.into(),
                },
                ..container::Style::default()
            });

            let add_overlay = container(add_pill)
                .width(Length::Fill)
                .height(Length::Fixed(QUEUE_ROW_HEIGHT))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Center)
                .padding(Padding {
                    top: 0.0,
                    right: 8.0,
                    bottom: 0.0,
                    left: 0.0,
                });

            hover(row_btn, add_overlay)
        } else {
            row_btn.into()
        };

        rows = rows.push(row_el);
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
// Shared Pure Helpers & Borderless Widget Styles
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

fn count_manual_upcoming_stats(queue: &[QueueItem], current_idx: Option<usize>) -> (usize, u64) {
    let start = current_idx.map_or(0, |cur| cur + 1);
    if start >= queue.len() {
        return (0, 0);
    }
    let mut count = 0usize;
    let mut total_secs = 0u64;
    for item in &queue[start..] {
        if item.is_automix {
            break;
        }
        count += 1;
        total_secs += u64::from(item.track.duration_seconds);
    }
    (count, total_secs)
}

fn format_queue_meta(track_count: usize, total_secs: u64) -> String {
    if track_count == 0 {
        return String::new();
    }
    let tracks_label = if track_count == 1 {
        "1 track".to_owned()
    } else {
        format!("{track_count} tracks")
    };
    let mins = total_secs / 60;
    if mins < 1 {
        tracks_label
    } else if mins < 60 {
        format!("{tracks_label} · {mins} min")
    } else {
        let hours = mins / 60;
        let rest = mins % 60;
        if rest == 0 {
            format!("{tracks_label} · {hours} h")
        } else {
            format!("{tracks_label} · {hours} h {rest} min")
        }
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

fn sync_pill_label(offset_secs: f64) -> String {
    let val = if offset_secs.is_finite() {
        offset_secs
    } else {
        0.0
    };
    if val.abs() < 0.005 {
        "Sync".to_owned()
    } else {
        format_sync_offset(val)
    }
}

fn lyrics_status_caption(lyrics: &Lyrics, offset_secs: f64) -> Option<&'static str> {
    if lyrics.unsure && offset_secs.abs() < 0.005 {
        Some(UNSURE_LYRICS_HINT)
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

fn is_wide_thumbnail(track: &Track) -> bool {
    track
        .thumbnails
        .last()
        .is_some_and(|t| t.height > 0 && f64::from(t.width) > f64::from(t.height) * 1.5)
}

/// Computes the per-line opacity mask inside the visible lyrics viewport clip
/// rectangle, matching `LyricsView.vue`'s `mask-image: linear-gradient(#000 70%, transparent 88%)`:
/// - Above `68%` of viewport height (`y_frac <= 0.68`): full opacity `1.0`.
/// - Between `68%` and `88%` (`0.68..=0.88`): smoothstep fade from `1.0` to `0.0`.
/// - Below `88%` (`y_frac > 0.88`): `0.0` (completely hidden so lines never
///   collide with `PlayerDock` or get sliced in half at the bottom).
///
/// When `fade_top` is enabled (`large` mode), also fades lines softly across the
/// top `22%` edge and hides lines clipped across the top boundary.
fn side_lyrics_fade_alpha(bounds: Rectangle, viewport: Rectangle, fade_top: bool) -> f32 {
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

    if line_bottom <= vp_top || line_top >= vp_bottom {
        return 0.0;
    }

    let y_frac = (line_bottom - vp_top) / viewport.height;
    let bottom_alpha = if y_frac <= SIDE_LYRICS_FADE_START {
        1.0
    } else if y_frac >= SIDE_LYRICS_FADE_END {
        0.0
    } else {
        1.0 - smoothstep(SIDE_LYRICS_FADE_START, SIDE_LYRICS_FADE_END, y_frac)
    };

    if !fade_top {
        return bottom_alpha;
    }

    if line_top < vp_top - 0.5 {
        return 0.0;
    }
    let top_frac = (line_top - vp_top) / viewport.height;
    let top_alpha = smoothstep(0.0, LARGE_LYRICS_TOP_FADE_END, top_frac);
    bottom_alpha.min(top_alpha)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Lightweight custom wrapper around a lyric text element that multiplies its
/// text color alpha by [`side_lyrics_fade_alpha`], creating a seamless bottom
/// fade over any translucent glass pane without solid painted overlay seams.
struct SideLyricsFadeLine<'a, M> {
    content: Element<'a, M>,
    fade_top: bool,
    override_color: Option<Color>,
}

impl<'a, M> SideLyricsFadeLine<'a, M> {
    fn new(
        content: impl Into<Element<'a, M>>,
        fade_top: bool,
        override_color: Option<Color>,
    ) -> Self {
        Self {
            content: content.into(),
            fade_top,
            override_color,
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for SideLyricsFadeLine<'_, M> {
    fn tag(&self) -> tree::Tag {
        struct SideLyricsFadeLineTag;
        tree::Tag::of::<SideLyricsFadeLineTag>()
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
        let fade_alpha = side_lyrics_fade_alpha(layout.bounds(), *viewport, self.fade_top);
        if fade_alpha < 0.01 {
            return;
        }
        let base_color = self.override_color.unwrap_or(style.text_color);
        let faded_style = renderer::Style {
            text_color: base_color.scale_alpha(fade_alpha),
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

impl<'a, M: 'a> From<SideLyricsFadeLine<'a, M>> for Element<'a, M> {
    fn from(line: SideLyricsFadeLine<'a, M>) -> Self {
        Self::new(line)
    }
}

fn hidden_vertical_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(0.0)
            .margin(0.0)
            .scroller_width(0.0),
    )
}

fn hidden_scrollable_style(
    palette: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_theme, _status| {
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
            },
        };

        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(palette.glass),
                border: Border::default(),
                shadow: Shadow::default(),
                icon: Color::TRANSPARENT,
            },
        }
    }
}

fn vertical_auto_hide_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .margin(3.0)
            .scroller_width(6.0),
    )
}

/// Matches Electron `tokens.css` scrollbars: completely invisible at rest,
/// gently revealing `ink @ 0.20` while hovering the scrollable and `ink @ 0.38`
/// while hovering the thumb directly.
fn auto_hide_scrollable_style(
    palette: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let hover_container_thumb = palette.ink.scale_alpha(0.20);
    let hover_thumb = palette.ink.scale_alpha(0.38);
    let drag_thumb = palette.ink.scale_alpha(0.50);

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
        background: Background::Color(palette.glass),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.45 } else { 0.16 }),
            offset: Vector::ZERO,
            blur_radius: 12.0,
        },
        icon: palette.ink2,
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
                        hover_thumb
                    } else {
                        hover_container_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_hovered {
                        hover_thumb
                    } else {
                        hover_container_thumb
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
                        hover_container_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_dragged {
                        drag_thumb
                    } else {
                        hover_container_thumb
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

/// Exact `--shadow-sleeve` elevation from `tokens.css`.
fn sleeve_shadow(palette: Palette) -> Shadow {
    if palette.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.38),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 22.0,
        }
    }
}

fn sleeve_button_style(
    palette: Palette,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base_shadow = sleeve_shadow(palette);
    let hover_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.48 } else { 0.22 }),
        offset: Vector::new(0.0, if palette.dark { 14.0 } else { 10.0 }),
        blur_radius: if palette.dark { 34.0 } else { 26.0 },
    };

    move |_theme, status| {
        let shadow = match status {
            button::Status::Hovered => hover_shadow,
            _ => base_shadow,
        };
        button::Style {
            background: None,
            text_color: palette.ink,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(radius),
            },
            shadow,
            ..button::Style::default()
        }
    }
}

fn title_link_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let text_color = match status {
            button::Status::Hovered => palette.ink.scale_alpha(0.84),
            button::Status::Pressed => palette.ink.scale_alpha(0.72),
            button::Status::Disabled | button::Status::Active => palette.ink,
        };
        button::Style {
            background: None,
            text_color,
            border: Border::default(),
            ..button::Style::default()
        }
    }
}

fn understated_badge_button_style(
    palette: Palette,
    accent: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        };

        let rest_fg = if accent { palette.accent } else { palette.ink2 };
        let hover_fg = if accent { palette.accent } else { palette.ink };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: rest_fg,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: hover_fg,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: hover_fg,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3.scale_alpha(0.40),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn borderless_icon_button<'a>(
    icon: Element<'a, UiMessage>,
    size: f32,
    active: bool,
    palette: Palette,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(0.0)
        .style(borderless_circle_button_style(palette, active))
        .on_press_maybe(on_press)
        .into()
}

fn compact_row_action_btn<'a>(
    icon: Element<'a, UiMessage>,
    palette: Palette,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    borderless_icon_button(icon, 24.0, false, palette, on_press)
}

fn typographic_tab_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let text_color = if active {
            palette.ink
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => palette.ink,
                button::Status::Disabled => palette.ink3.scale_alpha(0.45),
                button::Status::Active => palette.ink3,
            }
        };

        button::Style {
            background: None,
            text_color,
            border: Border::default(),
            shadow: Shadow::default(),
            ..button::Style::default()
        }
    }
}

fn borderless_circle_button_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        let fg = if active { palette.accent } else { palette.ink2 };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: if active { palette.accent } else { palette.ink },
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: if active { palette.accent } else { palette.ink },
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3.scale_alpha(0.32),
                border,
                ..button::Style::default()
            },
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

fn subtle_text_action_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.ink3,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3.scale_alpha(0.40),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn borderless_row_button_style(
    palette: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 11.0.into(),
        };

        let bg = if is_current {
            match status {
                button::Status::Hovered => Some(Background::Color(palette.ink.scale_alpha(0.18))),
                button::Status::Pressed => Some(Background::Color(palette.ink.scale_alpha(0.22))),
                _ => Some(Background::Color(palette.ink.scale_alpha(0.15))),
            }
        } else {
            match status {
                button::Status::Hovered => Some(Background::Color(palette.ink.scale_alpha(0.09))),
                button::Status::Pressed => Some(Background::Color(palette.ink.scale_alpha(0.15))),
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

fn frosted_pill_container_style(palette: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(palette.raise.scale_alpha(0.90))),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 18.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.28 } else { 0.10 }),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        ..container::Style::default()
    }
}

fn frosted_pill_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let alpha = match status {
            button::Status::Hovered => 0.96,
            button::Status::Pressed => 1.0,
            button::Status::Disabled => 0.55,
            button::Status::Active => 0.90,
        };
        button::Style {
            background: Some(Background::Color(palette.raise.scale_alpha(alpha))),
            text_color: palette.ink,
            border: Border {
                color: palette.border_strong,
                width: 1.0,
                radius: 18.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.26 } else { 0.10 }),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 14.0,
            },
            ..button::Style::default()
        }
    }
}

fn sync_inner_button_style(
    palette: Palette,
    highlighted: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        };

        let fg = if highlighted {
            palette.accent
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => palette.ink,
                button::Status::Disabled => palette.ink3.scale_alpha(0.45),
                button::Status::Active => palette.ink2,
            }
        };

        let bg = match status {
            button::Status::Hovered => Some(Background::Color(palette.ink.scale_alpha(0.09))),
            button::Status::Pressed => Some(Background::Color(palette.ink.scale_alpha(0.15))),
            _ => None,
        };

        button::Style {
            background: bg,
            text_color: fg,
            border,
            ..button::Style::default()
        }
    }
}

fn make_card_pill_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 18.0.into(),
        };

        let shadow = Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.28 } else { 0.10 }),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        };

        if active {
            let bg = match status {
                button::Status::Hovered => palette.accent_hover,
                button::Status::Pressed => palette.accent.scale_alpha(0.90),
                button::Status::Disabled => palette.accent.scale_alpha(0.40),
                button::Status::Active => palette.accent,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: palette.on_accent,
                border,
                shadow,
                ..button::Style::default()
            }
        } else {
            let bg = match status {
                button::Status::Hovered => palette.ink.scale_alpha(0.86),
                button::Status::Pressed => palette.ink.scale_alpha(0.78),
                button::Status::Disabled => palette.ink.scale_alpha(0.35),
                button::Status::Active => palette.ink,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: palette.well,
                border,
                shadow,
                ..button::Style::default()
            }
        }
    }
}

fn lyric_line_button_style(
    palette: Palette,
    base_color: Color,
    hover_inactive_color: Color,
    is_active: bool,
    selected: bool,
    accent_hover: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_color = if accent_hover {
        palette.accent
    } else if is_active {
        palette.ink
    } else {
        hover_inactive_color
    };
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
            radius: 10.0.into(),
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
            let text_color = match status {
                button::Status::Hovered => hover_color,
                button::Status::Pressed => palette.ink,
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

        assert_eq!(sync_pill_label(0.0), "Sync");
        assert_eq!(sync_pill_label(-0.001), "Sync");
        assert_eq!(sync_pill_label(0.25), "+0.25s");
        assert_eq!(sync_pill_label(-0.5), "-0.50s");

        assert_eq!(format_queue_meta(0, 0), "");
        assert_eq!(format_queue_meta(1, 45), "1 track");
        assert_eq!(format_queue_meta(3, 420), "3 tracks · 7 min");
        assert_eq!(format_queue_meta(12, 3600), "12 tracks · 1 h");
        assert_eq!(format_queue_meta(15, 4500), "15 tracks · 1 h 15 min");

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
            state.player.stream_bitrate_kbps = Some(256);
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

            // Normal studio-borrowed synced lyrics (no top banner)
            state.lyrics.lining_up = false;
            state.lyrics.offset_secs = 0.0;
            if let Some(lyrics) = state.lyrics.lyrics.as_mut() {
                lyrics.borrowed = true;
                lyrics.unsure = false;
            }
            state.config.appearance.panel_tab = PanelTab::Lyrics;
            let _ = side_panel(&state);

            // Lyric card picker mode & plain lyrics fallback
            state.lyrics.card_picker_open = true;
            state.lyrics.card_selected_lines = vec![0];
            let _ = side_panel(&state);

            state.lyrics.lyrics = Some(Lyrics {
                lines: Vec::new(),
                plain: Some(
                    "City lights blur in the rain\n\nDriving past midnight again".to_owned(),
                ),
                source: Some("LyricFind".to_owned()),
                borrowed: false,
                unsure: false,
            });
            let _ = side_panel(&state);
            state.lyrics.card_picker_open = false;
            let _ = side_panel(&state);

            // Stage-sized forced-dark shared lyrics view
            let stage_palette = Palette::forced_dark(theme::Seed::DEFAULT);
            let _ = lyrics_lines_view(&state, stage_palette, true, "ytmusic-stage-lyrics-scroll");
        }
    }

    #[test]
    fn scrollbars_are_invisible_at_rest_and_lyrics_scrollbar_is_hidden() {
        for dark in [true, false] {
            let palette = Palette::build(theme::Seed::DEFAULT, dark);
            let iced_theme = palette.iced_theme();

            let auto_hide = auto_hide_scrollable_style(palette);
            let rest = auto_hide(
                &iced_theme,
                scrollable::Status::Active {
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                rest.vertical_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );

            let hovered = auto_hide(
                &iced_theme,
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                hovered.vertical_rail.scroller.background,
                Background::Color(palette.ink.scale_alpha(0.38))
            );

            let hidden = hidden_scrollable_style(palette);
            let hidden_hovered = hidden(
                &iced_theme,
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: true,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                hidden_hovered.vertical_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );
        }
    }

    #[test]
    fn lyrics_status_caption_only_shows_hint_when_unsure() {
        let base_lines = vec![LyricLine {
            start_secs: 0.0,
            end_secs: 4.0,
            text: "City lights blur in the rain".to_owned(),
        }];

        let borrowed_sure = Lyrics {
            lines: base_lines.clone(),
            plain: None,
            source: Some("SponsorBlock · LRCLIB".to_owned()),
            borrowed: true,
            unsure: false,
        };
        assert_eq!(lyrics_status_caption(&borrowed_sure, 0.0), None);
        assert_eq!(lyrics_status_caption(&borrowed_sure, 0.25), None);

        let direct = Lyrics {
            lines: base_lines.clone(),
            plain: None,
            source: Some("LyricFind".to_owned()),
            borrowed: false,
            unsure: false,
        };
        assert_eq!(lyrics_status_caption(&direct, 0.0), None);

        let unsure = Lyrics {
            lines: base_lines,
            plain: None,
            source: Some("LRCLIB".to_owned()),
            borrowed: true,
            unsure: true,
        };
        assert_eq!(
            lyrics_status_caption(&unsure, 0.0),
            Some(UNSURE_LYRICS_HINT)
        );
        assert_eq!(lyrics_status_caption(&unsure, 0.5), None);
    }

    #[test]
    fn side_lyrics_fade_alpha_matches_68_to_88_percent_bottom_mask() {
        let vp = Rectangle {
            x: 0.0,
            y: 100.0,
            width: 344.0,
            height: 1000.0,
        };

        // Above 68% of viewport height stays full opacity 1.0.
        let top_line = Rectangle {
            x: 0.0,
            y: 108.0,
            width: 300.0,
            height: 30.0,
        };
        assert_eq!(side_lyrics_fade_alpha(top_line, vp, false), 1.0);

        let at_67_pct = Rectangle {
            x: 0.0,
            y: 740.0,
            width: 300.0,
            height: 30.0,
        };
        assert_eq!(side_lyrics_fade_alpha(at_67_pct, vp, false), 1.0);

        let at_68_pct = Rectangle {
            x: 0.0,
            y: 750.0,
            width: 300.0,
            height: 30.0,
        };
        assert!((side_lyrics_fade_alpha(at_68_pct, vp, false) - 1.0).abs() < 1e-6);

        // Midpoint of 68%..=88% (78%) smoothsteps cleanly to 0.5.
        let at_78_pct = Rectangle {
            x: 0.0,
            y: 850.0,
            width: 300.0,
            height: 30.0,
        };
        let mid_alpha = side_lyrics_fade_alpha(at_78_pct, vp, false);
        assert!((mid_alpha - 0.5).abs() < 1e-4);

        // At and below 88% is completely hidden (0.0) so lines never collide with PlayerDock.
        let at_88_pct = Rectangle {
            x: 0.0,
            y: 950.0,
            width: 300.0,
            height: 30.0,
        };
        assert!(side_lyrics_fade_alpha(at_88_pct, vp, false) <= 1e-6);

        let at_92_pct = Rectangle {
            x: 0.0,
            y: 990.0,
            width: 300.0,
            height: 30.0,
        };
        assert_eq!(side_lyrics_fade_alpha(at_92_pct, vp, false), 0.0);

        // Completely outside viewport bounds returns 0.0.
        let above_vp = Rectangle {
            x: 0.0,
            y: 40.0,
            width: 300.0,
            height: 30.0,
        };
        assert_eq!(side_lyrics_fade_alpha(above_vp, vp, false), 0.0);

        // Large mode (`fade_top = true`) also fades entering the top 22% and hides top-clipped lines.
        let near_top_large = side_lyrics_fade_alpha(top_line, vp, true);
        assert!(near_top_large > 0.0 && near_top_large < 1.0);
        let clipped_top = Rectangle {
            x: 0.0,
            y: 90.0,
            width: 300.0,
            height: 30.0,
        };
        assert_eq!(side_lyrics_fade_alpha(clipped_top, vp, true), 0.0);
    }
}

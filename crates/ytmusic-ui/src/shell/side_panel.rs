//! Right-hand contextual side panel (`Playing`, `Up next`, `Lyrics`, `Related`)
//! and shared synced lyrics renderer for `ytmusic-ui`.
//!
//! Renders transparently inside the outer rounded glass pane supplied by the
//! main shell, using pure typographic tabs, borderless controls, generous
//! floating-dock scroll clearance, and color-only synced lyric transitions.

use std::ops::Range;
use std::sync::Arc;

use iced::advanced::widget::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, hover, mouse_area, opaque, row, scrollable, space,
    stack, text,
};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Renderer, Shadow, Size,
    Theme, Vector, border, mouse,
};
use ytmusic_core::{
    AppearanceSettings, BrowseTarget, Item, ItemKind, LikeStatus, Lyrics, PanelTab, QueueItem,
    Section, SectionLayout, Track, VideoType, WatchEndpoint, best_thumbnail, clock,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::shell::sidebar::{self, LEAST_PAGE_WIDTH};
use crate::state::{PreviewLine, UiMessage, UiState};
use crate::theme::{
    self, FONT_BOLD, FONT_HEADING, FONT_MEDIUM, FONT_SEMIBOLD, FONT_TITLE, Palette,
};
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::balance::balanced_width;
use crate::widgets::cards::{self, CardActions};
use crate::widgets::clip_text::clip_text;
use crate::widgets::drag::{DropTarget, Mark, drag_source, draggable, drop_target};
use crate::widgets::fade::strips;
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::hover_row::{Frame, hover_row};
use crate::widgets::long_list::long_list;
use crate::widgets::lyrics_follow::{Follow, lyrics_follow};
use crate::widgets::lyrics_preview::lyrics_preview;
use crate::widgets::media::{cover, cover_rect, dim_cover, empty_state, skeleton_rows};
use crate::widgets::mood_tile::mood_tile;
use crate::widgets::playing_bars::playing_bars;
use crate::widgets::scroll_bar;
use crate::widgets::smooth_scroll::{pulled, smooth};
use crate::widgets::video::video;

/// Stable scrollable widget ID for the side-panel Lyrics viewport so smooth
/// active-line auto-scroll can target it reliably.
/// What the lines of the lyrics look like, and how much room there is around them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LyricShape {
    size: f32,
    line_height: f32,
    font: iced::Font,
    /// Above and below each line.
    gap: f32,
    above: f32,
    below: f32,
    sides: f32,
}

impl LyricShape {
    fn new(state: &UiState, large: bool) -> Self {
        if !large {
            return Self {
                size: 25.0,
                line_height: 1.18,
                font: FONT_HEADING,
                gap: 9.0,
                above: 8.0,
                below: 340.0,
                sides: 20.0,
            };
        }
        let size = (state.viewport_w * 0.035).clamp(30.0, 60.0);
        // Room for the first line and the last to get to where the one being sung belongs
        let (above, below) = if state.viewport_h > 700.0 {
            (0.3, 0.5)
        } else {
            (0.16, 0.36)
        };
        Self {
            size,
            line_height: 1.1,
            font: FONT_TITLE,
            gap: size * 0.3,
            above: state.viewport_h * above,
            below: state.viewport_h * below,
            sides: 0.0,
        }
    }
}

const LYRICS_SCROLLABLE_ID: &str = "ytmusic-side-lyrics-scroll";
const STAGE_LYRICS_SCROLL_ID: &str = "ytmusic-stage-lyrics-scroll";

pub(crate) const PANEL_MIN_WIDTH: f32 = 332.0;
const PANEL_MAX_WIDTH: f32 = 520.0;
const PANEL_DEFAULT_WIDTH: f32 = 348.0;
const PANEL_HEADER_HEIGHT: f32 = 56.0;
/// `calc(var(--dock) + 34px)` = `80px + 34px` so scrolled bottom rows never collide with PlayerDock.
const DOCK_SCROLL_CLEARANCE: f32 = 114.0;
/// `calc(var(--dock) + 28px)` in `NowPlaying.vue`.
const PLAYING_CLEARANCE: f32 = 108.0;
/// `calc(var(--dock) + 24px)` = `80px + 24px` matching `LyricsView.vue`'s floating `.bar`.
const DOCK_TOOLBAR_CLEARANCE: f32 = 104.0;
const UNSURE_LYRICS_HINT: &str = "The video is not timed like the song these lyrics are from. Click the line you hear and the rest will follow.";
const QUEUE_ROW_HEIGHT: f32 = 60.0;
const QUEUE_CURRENT_ROW_HEIGHT: f32 = 64.0;
const QUEUE_ROW_RADIUS: f32 = 11.0;
/// Below the last row, apart from what the player covers.
const QUEUE_TAIL: f32 = 24.0;
/// What the song that is being moved is drawn with.
const LIFTED: f32 = 0.35;
const RELATED_CARD_WIDTH: f32 = 136.0;
const UP_NEXT_PREVIEW_LIMIT: usize = 3;
const CARD_PADDING: f32 = 16.0;
const CARD_RADIUS: f32 = 14.0;

// ---------------------------------------------------------------------------
// Public Entry Points
// ---------------------------------------------------------------------------

/// Renders the right-hand contextual side panel (`Playing`, `Up next`,
/// `Lyrics`, `Related`) transparently inside the shell's rounded glass pane,
/// with pure typographic tabs and a borderless close control.
pub fn side_panel<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.shell_palette;
    let panel_width = current_width(state);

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

/// The lyrics themselves. From one line to the next only colours change, so no text ever moves.
fn lyrics_lines_view<'a>(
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
        return if large {
            space().into()
        } else {
            lyrics_loading_skeleton(palette)
        };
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
        let lyrics = &state.lyrics;
        lyrics
            .active_line
            .or_else(|| lyrics.line_at(state.effective_position()))
    } else {
        None
    };

    let pad_x = LyricShape::new(state, large).sides;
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

    // Always there, or the list below would lose its place when a banner comes or goes
    root = root.push(if has_banner {
        top_banners
    } else {
        Column::new()
    });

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
    let list = smooth(
        scrollable(scroll_body)
            .id(scroll_id)
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(hidden_vertical_scrollbar())
            .style(hidden_scrollable_style(palette)),
    );
    let viewport = container(if has_synced {
        let place = if large { 0.40 } else { 0.34 };
        lyrics_follow(list, Follow::new(&state.lyrics, active_idx, place))
    } else {
        list
    })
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
        icons::X.size(16.0).into(),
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
            icons::MUSIC_NOTES.at(26.0, palette.ink3),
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
    let watching = state.shows_video();
    let media_stage: Element<'a, UiMessage> = {
        let cover_url = track_cover_url(track, &state.images, 544);
        let is_wide = watching || is_wide_thumbnail(track);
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

        // The picture of the song stands in for its video until that is there
        let art = match state.video.as_ref().filter(|_| watching) {
            Some(screen) => video(screen, Size::new(art_w, art_h), SLEEVE_RADIUS),
            None => art,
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
    let title_text = clip_text(track.title.as_str())
        .size(23.0)
        .font(FONT_HEADING)
        .line_height(1.16)
        .lines(2);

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

    let mut words_col = Column::new().width(Length::Fill).push(title_el);

    if let Some(artists_el) = clickable_artists_row(track, palette) {
        words_col = words_col.push(artists_el);
    }

    let has_video_toggle = state.is_music_video();

    let titles_row = row![
        words_col,
        playing_title_actions(state, track, has_video_toggle, palette),
    ]
    .spacing(2.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    let sides = Padding::ZERO.horizontal(PAD_X);
    let mut body = Column::new()
        .width(Length::Fill)
        .spacing(16.0)
        .padding(sides.bottom(PLAYING_CLEARANCE));
    // A video stays in view while the rest scrolls
    let above = if watching {
        Some(container(media_centered).padding(sides.bottom(16.0)))
    } else {
        body = body.push(media_centered);
        None
    };
    body = body.push(titles_row);

    let lines = state.lyrics.preview(state.effective_position());
    if !lines.is_empty() {
        body = body.push(lyrics_card(lines, state.lyrics.loading, palette));
    }

    let upcoming = upcoming_queue_items(state, UP_NEXT_PREVIEW_LIMIT);
    if !upcoming.is_empty() {
        body = body.push(up_next_preview_section(&upcoming, state, palette));
    }

    let rest = smooth(
        scrollable(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(scroll_bar::over())
            .style(scroll_bar::style(palette)),
    );
    column![above, rest].into()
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
                        .size(15.0)
                        .color(palette.ink2)
                        .line_height(1.4)
                        .shaping(text::Shaping::Auto),
                );
            }

            if let Some(target) = artist.browse.as_ref() {
                links = links.push(
                    button(
                        text(artist.text.as_str())
                            .size(15.0)
                            .line_height(1.4)
                            .shaping(text::Shaping::Auto),
                    )
                    .padding(0.0)
                    .style(inline_link_button_style(palette, palette.ink2))
                    .on_press(UiMessage::OpenBrowse(target.clone())),
                );
            } else {
                links = links.push(
                    text(artist.text.as_str())
                        .size(15.0)
                        .color(palette.ink2)
                        .line_height(1.4)
                        .shaping(text::Shaping::Auto),
                );
            }
        }
        return Some(links.wrap().into());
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
                    .size(15.0)
                    .line_height(1.4)
                    .shaping(text::Shaping::Auto),
            )
            .padding(0.0)
            .style(inline_link_button_style(palette, palette.ink2))
            .on_press(UiMessage::OpenBrowse(target))
            .into(),
        )
    } else {
        Some(
            text(author)
                .size(15.0)
                .color(palette.ink2)
                .line_height(1.4)
                .shaping(text::Shaping::Auto)
                .into(),
        )
    }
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
        let showing_video = state.shows_video();
        actions = actions.push(borderless_icon_button(
            icons::VIDEO_CAMERA.fill_if(showing_video).size(22.0).into(),
            36.0,
            showing_video,
            palette,
            Some(UiMessage::ToggleVideo),
        ));
    }

    let heart_btn = borderless_icon_button(
        icons::HEART.fill_if(is_liked).size(22.0).into(),
        36.0,
        is_liked,
        palette,
        Some(UiMessage::ToggleLikeCurrent),
    );

    let menu_btn = borderless_icon_button(
        icons::DOTS_THREE.bold().size(24.0).into(),
        36.0,
        false,
        palette,
        Some(song_menu(track)),
    );

    actions.push(heart_btn).push(menu_btn).into()
}

/// Opens the menu of a song where the pointer is.
fn song_menu(track: &Track) -> UiMessage {
    UiMessage::OpenItemContextMenu {
        item: item_from_track(track),
        anchor_x: 0.0,
        anchor_y: 0.0,
    }
}

/// The lines being sung, on the colour of the sleeve.
fn lyrics_card<'a>(
    lines: Vec<PreviewLine>,
    is_loading: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let (ink, rest, over, share) = if palette.dark {
        (Color::WHITE, 0.5, Color::WHITE, 0.12)
    } else {
        (palette.ink, 0.62, palette.ink, 0.10)
    };
    let ink = ink.scale_alpha(if is_loading { 0.42 } else { 1.0 });
    let ground = palette.glow[0];
    let hovered = theme::mix_oklab(ground, over, share);

    button(lyrics_preview(lines, ink, ink.scale_alpha(rest)))
        .width(Length::Fill)
        .padding(CARD_PADDING)
        .style(move |_theme: &Theme, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Hovered | button::Status::Pressed => hovered,
                _ => ground,
            })),
            border: border::rounded(CARD_RADIUS),
            ..button::Style::default()
        })
        .on_press(UiMessage::SelectPanelTab(PanelTab::Lyrics))
        .into()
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
    state: &'a UiState,
    palette: Palette,
) -> Element<'a, UiMessage> {
    // The rows reach into the padding, so that only their hover shows it
    const REACH: f32 = 8.0;
    let images = &state.images;

    let header = row![
        text("Next up")
            .size(15.0)
            .font(FONT_BOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        button(
            text("Open queue")
                .font(FONT_SEMIBOLD)
                .size(14.0)
                .wrapping(text::Wrapping::None),
        )
        .padding(0.0)
        .style(inline_link_button_style(palette, palette.ink2))
        .on_press(UiMessage::SelectPanelTab(PanelTab::Queue)),
    ]
    .align_y(Vertical::Center)
    .height(21.0);

    let mut card = column![container(header).padding(Padding {
        top: 0.0,
        right: REACH,
        bottom: 8.0,
        left: REACH,
    })];

    for &(index, item) in upcoming {
        let words = column![
            clip_text(item.track.title.as_str())
                .size(14.0)
                .font(FONT_MEDIUM)
                .line_height(1.4)
                .color(palette.ink),
            clip_text(display_track_artists(&item.track))
                .size(13.0)
                .line_height(1.4)
                .color(palette.ink2),
        ]
        .width(Length::Fill);
        let sleeve = cover(
            track_cover_url(&item.track, images, 96),
            48.0,
            8.0,
            false,
            images,
            palette,
        );
        let next = button(row![sleeve, words].spacing(12.0).align_y(Vertical::Center))
            .width(Length::Fill)
            .padding([7.0, REACH])
            .style(borderless_row_button_style(palette, false))
            .on_press(UiMessage::PlayQueueIndex(index));
        let next = mouse_area(next).on_right_press(song_menu(&item.track));
        card = card.push(drag_source(
            next,
            Some(move || UiMessage::DragStart {
                item: item_from_track(&item.track),
                from: Some(index),
            }),
        ));
    }

    container(card)
        .width(Length::Fill)
        .padding([CARD_PADDING, CARD_PADDING - REACH])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
            border: border::rounded(CARD_RADIUS),
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Tab 2: Up Next / Queue (Borderless 60px Rows + Subtle Autoplay Section)
// ---------------------------------------------------------------------------

fn queue_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    queue_list(state, palette, DOCK_SCROLL_CLEARANCE)
}

/// What of the queue is still to come and was put there by someone, which is where songs can be put.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OwnSongs {
    from: usize,
    to: usize,
}

impl OwnSongs {
    fn of(queue: &[QueueItem], current: Option<usize>) -> Self {
        let from = current.map_or(0, |current| current + 1).min(queue.len());
        let count = queue[from..].iter().take_while(|item| !item.is_automix);
        Self {
            from,
            to: from + count.count(),
        }
    }

    fn is_empty(self) -> bool {
        self.from == self.to
    }

    fn contains(self, place: usize) -> bool {
        (self.from..self.to).contains(&place)
    }

    fn first(self) -> Option<DropTarget> {
        (!self.is_empty()).then_some(DropTarget::Queue(self.from))
    }

    /// What a row takes on its upper and its lower half.
    fn targets(self, place: usize, current: Option<usize>) -> Option<(DropTarget, DropTarget)> {
        if self.is_empty() {
            None
        } else if self.contains(place) {
            Some((DropTarget::Queue(place), DropTarget::Queue(place + 1)))
        } else if current == Some(place) {
            Some((DropTarget::Queue(self.from), DropTarget::Queue(self.from)))
        } else {
            // What has played and what is suggested
            Some((DropTarget::Cover, DropTarget::Cover))
        }
    }

    /// Where a row shows that a song would land on `target`.
    fn mark(self, place: usize, target: &DropTarget, color: Color) -> Option<Mark> {
        let at = match target {
            DropTarget::Queue(at) => *at,
            DropTarget::QueueEnd => self.to,
            _ => return None,
        };
        if self.is_empty() {
            None
        } else if place == at && self.contains(place) {
            Some(Mark::Before(color))
        } else if place + 1 == at && at == self.to {
            Some(Mark::After(color))
        } else {
            None
        }
    }
}

/// What is playing and what comes after it, with `below` left free at the end.
pub fn queue_list<'a>(state: &'a UiState, palette: Palette, below: f32) -> Element<'a, UiMessage> {
    let queue = &state.player.queue;
    let total = queue.len();
    let current_idx = state.player.current_index.filter(|&i| i < total);
    let own = OwnSongs::of(queue, current_idx);
    let drag = state.drag.as_ref();
    // Where there are no rows to put it between, a song goes to the end
    let anywhere = |list: Element<'a, UiMessage>| -> Element<'a, UiMessage> {
        let is_over =
            own.is_empty() && drag.is_some_and(|drag| drag.is_over(&DropTarget::QueueEnd));
        let frame = Mark::Around(palette.accent.scale_alpha(0.55), CARD_RADIUS);
        drop_target(list, drag, DropTarget::QueueEnd)
            .mark(is_over.then_some(frame))
            .into()
    };
    if queue.is_empty() {
        return anywhere(empty_state(
            icons::QUEUE.at(26.0, palette.ink3),
            "Queue is empty",
            "Play something and the tracks after it line up here. Right click any track to add it.",
            None,
            palette,
        ));
    }

    let upcoming_count = count_upcoming_tracks(state);
    let (manual_upcoming_count, manual_upcoming_secs) =
        count_manual_upcoming_stats(queue, current_idx);

    let mut list = Column::new().width(Length::Fill).padding(Padding {
        top: 0.0,
        right: 8.0 + scroll_bar::ROOM,
        bottom: below,
        left: 8.0,
    });

    let mut shown_next_header = false;
    let mut shown_autoplay_header = false;

    if current_idx.is_none() {
        shown_next_header = true;
        let all_secs: u64 = queue
            .iter()
            .map(|q| u64::from(q.track.duration_seconds))
            .sum();
        let header =
            queue_section_header(state, total, all_secs, upcoming_count > 0, false, palette);
        list = list.push(drop_target(header, drag, own.first()));
    }

    for item in queue {
        if let Some(url) = track_cover_url(&item.track, &state.images, 96) {
            state.images.get(url);
        }
    }
    let row = move |idx: usize| queue_row(state, idx, current_idx, own, palette);
    // Rows of one height, between what is not
    let rows = |places: Range<usize>| {
        (!places.is_empty()).then(|| {
            long_list(
                places.len(),
                QUEUE_ROW_HEIGHT,
                0.0,
                &state.images,
                move |place| row(places.start + place),
            )
        })
    };
    let mut from = 0;

    for (idx, q_item) in queue.iter().enumerate() {
        let is_current = current_idx == Some(idx);
        let is_first_upcoming = current_idx.is_some_and(|cur| idx == cur + 1);

        if is_first_upcoming && !q_item.is_automix && !shown_next_header {
            shown_next_header = true;
            list = list.push(rows(from..idx));
            from = idx;
            let header = queue_section_header(
                state,
                manual_upcoming_count,
                manual_upcoming_secs,
                upcoming_count > 0,
                true,
                palette,
            );
            list = list.push(drop_target(header, drag, own.first()));
        }

        if q_item.is_automix && !shown_autoplay_header {
            shown_autoplay_header = true;
            list = list.push(rows(from..idx));
            from = idx;
            let show_clear_here = !shown_next_header && upcoming_count > 0;
            list = list.push(autoplay_section_header(palette, show_clear_here));
        }

        if is_current {
            list = list.push(rows(from..idx));
            list = list.push(row(idx));
            from = idx + 1;
        }
    }
    list = list.push(rows(from..total));

    anywhere(pulled(
        scrollable(list)
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(scroll_bar::over())
            .style(scroll_bar::style(palette)),
        state.drag.is_some(),
        below - QUEUE_TAIL,
    ))
}

fn queue_section_header<'a>(
    state: &'a UiState,
    track_count: usize,
    total_secs: u64,
    show_clear: bool,
    top_gap: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let meta = format_queue_meta(track_count, total_secs);

    let mut label_col = Column::new().spacing(2.0).width(Length::Fill).push(
        clip_text("Next in the queue")
            .size(15.0)
            .font(FONT_BOLD)
            .color(palette.ink),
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

    let head_button = |icon: icons::Icon, message| {
        borderless_icon_button(icon.size(16.0).into(), 28.0, false, palette, Some(message))
    };
    let save = state
        .account
        .signed_in
        .then(|| head_button(icons::PLAYLIST, UiMessage::SaveQueueAsPlaylist));
    let clear = show_clear.then(|| head_button(icons::TRASH, UiMessage::QueueClearUpcoming));
    header_row = header_row.push(row![].push(save).push(clear).spacing(2.0));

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
            icons::TRASH.size(15.5).into(),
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

fn queue_row<'a>(
    state: &'a UiState,
    idx: usize,
    current_idx: Option<usize>,
    own: OwnSongs,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let q_item = &state.player.queue[idx];
    let track = &q_item.track;
    let is_current = current_idx == Some(idx);
    let is_past = current_idx.is_some_and(|current| idx < current);
    let is_playing = state.is_playing();
    let drag = state.drag.as_ref();
    // The one that is being moved
    let is_lifted = drag.is_some_and(|drag| drag.from == Some(idx));
    let strength = if is_lifted { LIFTED } else { 1.0 };
    let accent = palette.accent;
    let palette = palette.faded(strength);

    let frame = Frame {
        height: if is_current {
            QUEUE_CURRENT_ROW_HEIGHT
        } else {
            QUEUE_ROW_HEIGHT
        },
        radius: QUEUE_ROW_RADIUS,
        surface: Box::new(move |hovered, pressed| {
            let share = match (is_current, hovered, pressed) {
                (true, _, true) => 0.22,
                (true, true, false) => 0.18,
                (true, false, false) | (false, _, true) => 0.15,
                (false, true, false) => 0.09,
                (false, false, false) => return None,
            };
            Some(palette.ink.scale_alpha(share))
        }),
        on_play: Some(Box::new(move || UiMessage::PlayQueueIndex(idx))),
        on_menu: Some(Box::new(move || {
            if is_current || q_item.is_automix {
                song_menu(track)
            } else {
                UiMessage::OpenQueueContextMenu {
                    index: idx,
                    anchor_x: 0.0,
                    anchor_y: 0.0,
                }
            }
        })),
    };
    let row = hover_row(frame, move |hovered| {
        let images = &state.images;
        let thumb = dim_cover(
            track_cover_url(track, images, 96),
            44.0,
            8.0,
            false,
            images,
            palette,
            strength,
        );
        let (title_color, artist_color) = if is_current {
            (palette.accent, palette.ink2)
        } else if is_past {
            (palette.ink2, palette.ink3)
        } else {
            (palette.ink, palette.ink2)
        };
        let words = column![
            clip_text(track.title.as_str())
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .line_height(1.2)
                .color(title_color),
            clip_text(display_track_artists(track))
                .size(13.0)
                .line_height(1.2)
                .color(artist_color),
        ]
        .spacing(2.0)
        .width(Length::Fill);

        let content = row![thumb, words]
            .spacing(12.0)
            .padding([0.0, 8.0])
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .height(Length::Fill);
        if is_current {
            return content
                .push(playing_bars(is_playing, palette.accent, 14.0))
                .into();
        }
        let grip = icons::DOTS_SIX_VERTICAL.at(
            16.0,
            palette.ink3.scale_alpha(if hovered { 1.0 } else { 0.25 }),
        );
        content
            .push(queue_row_end(track, idx, hovered, palette))
            .push((!q_item.is_automix).then_some(grip))
            .into()
    });

    let row = drag_source(
        row,
        Some(move || UiMessage::DragStart {
            item: item_from_track(track),
            // What is playing stays where it is, and what is suggested is not in the queue yet
            from: (!is_current).then_some(idx),
        }),
    );
    let targets = own.targets(idx, current_idx);
    let over = drag.and_then(|drag| drag.over.as_ref());
    let mark = over.and_then(|over| own.mark(idx, over, accent));
    let (upper, lower) = targets.unzip();
    drop_target(row, drag, upper).below(lower).mark(mark).into()
}

/// How long a song is, or what takes it out of the queue while the pointer is on the row.
fn queue_row_end<'a>(
    track: &Track,
    idx: usize,
    hovered: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let length = if track.duration_seconds > 0 {
        clock(f64::from(track.duration_seconds))
    } else {
        String::new()
    };
    let time = text(length)
        .size(13.0)
        .color(if hovered {
            Color::TRANSPARENT
        } else {
            palette.ink3
        })
        .wrapping(text::Wrapping::None);
    let time = container(column![space().width(36.0), time].align_x(Horizontal::Right))
        .height(28.0)
        .align_y(Vertical::Center);
    let remove = hovered.then(|| {
        container(borderless_icon_button(
            icons::X.size(14.0).into(),
            28.0,
            false,
            palette,
            Some(UiMessage::QueueRemoveIndex(idx)),
        ))
        .align_right(Length::Fill)
    });
    stack![time].push(remove).into()
}

// ---------------------------------------------------------------------------
// Tab 3: Lyrics (Color-Only Synced Lines + Minimal Frosted Bottom Toolbar)
// ---------------------------------------------------------------------------

fn lyrics_tab<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    lyrics_pane(state, palette, false)
}

/// The lyrics with a bar in the corner while the pointer is over them, `large` for full screen.
pub fn lyrics_pane<'a>(
    state: &'a UiState,
    palette: Palette,
    large: bool,
) -> Element<'a, UiMessage> {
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
        large,
        if large {
            STAGE_LYRICS_SCROLL_ID
        } else {
            LYRICS_SCROLLABLE_ID
        },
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
                bottom: if large { 16.0 } else { DOCK_TOOLBAR_CLEARANCE },
                left: 16.0,
            });
        let floating_bar: Element<'a, UiMessage> = if large && state.stage.resting {
            space().into()
        } else {
            floating_bar.into()
        };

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

        let minus_btn = button(container(icons::MINUS.size(13.5)).center(Length::Fill))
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

        let plus_btn = button(container(icons::PLUS.size(13.5)).center(Length::Fill))
            .width(Length::Fixed(26.0))
            .height(Length::Fixed(28.0))
            .padding(0.0)
            .style(sync_inner_button_style(palette, false))
            .on_press(UiMessage::LyricsNudgeOffset(0.25));

        let line_up_btn = button(container(icons::EAR.size(13.5)).center(Length::Fill))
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
        .align_y(Vertical::Center);
        let glass = Frost::new(palette, 18.0)
            .tint(palette.raise, 0.9)
            .blur(18.0, 1.0)
            .flat();
        let sync_pill = frosted(glass, sync_pill);

        bar_row = bar_row.push(sync_pill);
    }

    let card_open = state.lyrics.card_picker_open;

    let make_card_btn = button(
        row![
            icons::QUOTES.fill().size(15.0),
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
    let shape = LyricShape::new(state, large);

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
            top: shape.above,
            right: shape.sides,
            bottom: shape.below,
            left: shape.sides,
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

        let line_el = text(display_text)
            .size(shape.size)
            .font(shape.font)
            .line_height(shape.line_height)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill);

        let faded_line: Element<'a, UiMessage> = SideLyricsFadeLine::new(line_el, large, None)
            .balanced(display_text, shape)
            .into();

        let line_btn = button(faded_line)
            .width(Length::Fill)
            .padding([shape.gap, 0.0])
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
    let shape = LyricShape::new(state, large);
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
            top: shape.above,
            right: shape.sides,
            bottom: if large { shape.below } else { 260.0 },
            left: shape.sides,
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
        .size(if large { 17.0 } else { 13.0 })
        .line_height(1.38_f32)
        .color(palette.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill);

    let content: Element<'a, UiMessage> = if dismissible {
        row![
            hint_text,
            borderless_icon_button(
                icons::X.size(13.0).into(),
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
        icons::X.size(13.0).into(),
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

fn lyrics_loading_skeleton<'a>(palette: Palette) -> Element<'a, UiMessage> {
    const LINE_PORTIONS: [u16; 8] = [76, 58, 86, 48, 72, 82, 54, 66];

    let mut col = Column::with_capacity(LINE_PORTIONS.len())
        .width(Length::Fill)
        .spacing(18.0)
        .padding(Padding {
            top: 16.0,
            right: 20.0,
            bottom: DOCK_SCROLL_CLEARANCE,
            left: 20.0,
        });

    for (i, &portion) in LINE_PORTIONS.iter().enumerate() {
        let fill = if i == 1 {
            palette.ink.scale_alpha(0.16)
        } else {
            palette.ink.scale_alpha(0.08)
        };
        let bar = container(space())
            .width(Length::FillPortion(portion))
            .height(Length::Fixed(22.0))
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
                right: 12.0 + scroll_bar::ROOM,
                bottom: DOCK_SCROLL_CLEARANCE,
                left: 12.0,
            })
            .into();
    }

    let Some(page) = state.related_page.as_ref() else {
        if state.player.track.is_none() {
            return empty_state(
                icons::COMPASS.at(26.0, palette.ink3),
                "Nothing playing yet",
                "Music like the current track shows up here.",
                None,
                palette,
            );
        }
        return empty_state(
            icons::COMPASS.at(26.0, palette.ink3),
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
            icons::COMPASS.at(26.0, palette.ink3),
            "No related music yet",
            "Nothing related was found for this track.",
            None,
            palette,
        );
    }

    let mut sections_col = Column::with_capacity(visible_sections.len())
        .width(Length::Fill)
        .spacing(30.0)
        .padding(Padding {
            top: 0.0,
            right: 12.0 + scroll_bar::ROOM,
            bottom: DOCK_SCROLL_CLEARANCE,
            left: 12.0,
        });

    for section in visible_sections {
        sections_col = sections_col.push(related_section(state, section, palette));
    }

    smooth(
        scrollable(sections_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(scroll_bar::over())
            .style(scroll_bar::style(palette)),
    )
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
                    .size(17.0)
                    .font(FONT_HEADING)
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
                    icons::CARET_RIGHT.at(13.0, palette.ink3),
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
                .filter_map(|item| {
                    let target = item.browse.clone()?;
                    Some(mood_tile(item, palette, UiMessage::OpenBrowse(target)))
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
                let songs: Arc<[Item]> = section.items.as_slice().into();
                let card_els: Vec<Element<'a, UiMessage>> = section
                    .items
                    .iter()
                    .map(|item| related_card(state, item, &songs, palette))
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
    // As in `Sections.vue` and `TrackRow.vue` for narrow lists
    const MOST: usize = 6;
    const ROW_HEIGHT: f32 = 56.0;
    let mut rows = Column::with_capacity(MOST).width(Length::Fill);

    let is_playing = state.is_playing();
    let songs: Arc<[Item]> = section.items.as_slice().into();

    for item in section.items.iter().take(MOST) {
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
            clip_text(item.title.as_str())
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .line_height(1.4)
                .color(title_color),
        )
        .width(Length::Fill)
        .clip(true);

        let subtitle = related_item_subtitle(item);
        let sub_text = container(
            clip_text(subtitle)
                .size(14.0)
                .line_height(1.4)
                .color(palette.ink2),
        )
        .width(Length::Fill)
        .clip(true);

        let meta_col = column![title_text, sub_text].width(Length::Fill);

        let mut content_row = Row::new()
            .spacing(12.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .height(Length::Fill)
            .push(thumb)
            .push(meta_col);

        if is_current {
            content_row = content_row.push(playing_bars(is_playing, palette.accent, 14.0));
        } else if let Some(dur) = item
            .duration
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            content_row = content_row.push(
                text(dur)
                    .size(14.0)
                    .color(palette.ink2)
                    .wrapping(text::Wrapping::None),
            );
        }

        let row_btn = button(content_row)
            .width(Length::Fill)
            .height(Length::Fixed(ROW_HEIGHT))
            .padding(Padding {
                top: 0.0,
                right: 4.0,
                bottom: 0.0,
                left: 6.0,
            })
            .clip(true)
            .style(borderless_row_button_style(palette, is_current))
            .on_press_maybe(
                (!item.unavailable)
                    .then(|| related_item_primary_action(item, &songs))
                    .flatten(),
            );

        let row_el: Element<'a, UiMessage> = if item.kind.is_playable_track() && !item.unavailable {
            let add_pill = container(compact_row_action_btn(
                icons::PLUS.size(13.0).into(),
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
                .height(Length::Fixed(ROW_HEIGHT))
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

        rows = rows.push(draggable(row_el, item));
    }

    rows.into()
}

fn related_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    section_items: &Arc<[Item]>,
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
        msg.watching(true)
    } else {
        UiMessage::Noop
    };

    let hint = on_open.hint();
    let on_play = if item.kind.is_playable_track() {
        related_item_primary_action(item, section_items).map(|play| play.watching(false))
    } else {
        item.play
            .as_ref()
            .map(|ep| UiMessage::PlayWatchEndpoint(ep.clone()))
    };

    let card = ahead(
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
        ),
        hint,
    );
    draggable(card, item)
}

fn related_item_primary_action(item: &Item, section_items: &Arc<[Item]>) -> Option<UiMessage> {
    if item.kind.is_playable_track() {
        Some(UiMessage::PlayItem {
            item: item.clone(),
            context_items: Arc::clone(section_items),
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

/// How wide the panel is at the moment. It is the first to give way when the page gets too narrow.
pub(crate) fn current_width(state: &UiState) -> f32 {
    const GAPS: f32 = 40.0;
    let wanted = clamp_panel_width(state.config.appearance.panel_width);
    let room = state.viewport_w - sidebar::current_width(state) - LEAST_PAGE_WIDTH - GAPS;
    if room.is_finite() {
        wanted.min(room.max(PANEL_MIN_WIDTH))
    } else {
        wanted
    }
}

/// Makes the panel as wide as it is dragged.
pub fn resize(look: &mut AppearanceSettings, wanted: f32) {
    look.panel_width = clamp_panel_width(wanted);
}

fn clamp_panel_width(raw: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH)
    } else {
        PANEL_DEFAULT_WIDTH
    }
}

fn track_cover_url<'a>(track: &'a Track, images: &ImageCache, min_size: u32) -> Option<&'a str> {
    if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty())
        && images.has(local)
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
        .find(|u| !u.is_empty() && images.has(u))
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
        .find(|u| !u.is_empty() && images.has(u))
    {
        return Some(any_cached);
    }
    best_thumbnail(&item.thumbs, min_size)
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

pub fn item_from_track(track: &Track) -> Item {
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
        colour: None,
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

/// How strong the lyrics are at a place in their box, given as a share of its height. The
/// `mask-image` of `LyricsView.vue`.
fn lyrics_mask(share: f32, large: bool) -> f32 {
    let up = if large { share / 0.22 } else { 1.0 };
    let down = if large {
        (1.0 - share) / 0.28
    } else {
        (0.88 - share) / 0.18
    };
    up.min(down).clamp(0.0, 1.0)
}

/// Lightweight custom wrapper around a lyric text element that multiplies its
/// text color alpha by [`lyrics_mask`], creating a seamless bottom
/// fade over any translucent glass pane without solid painted overlay seams.
struct SideLyricsFadeLine<'a, M> {
    content: Element<'a, M>,
    fade_top: bool,
    override_color: Option<Color>,
    /// A lyric line and its shape, to break it into lines of about the same length.
    balanced: Option<(&'a str, LyricShape)>,
}

/// The width a lyric line was given and the one it was balanced to.
#[derive(Default)]
struct Balanced {
    line: String,
    given: f32,
    size: f32,
    width: f32,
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
            balanced: None,
        }
    }

    const fn balanced(mut self, line: &'a str, shape: LyricShape) -> Self {
        self.balanced = Some((line, shape));
        self
    }
}

impl<M> Widget<M, Theme, Renderer> for SideLyricsFadeLine<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Balanced>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Balanced::default())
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
        let mut limits = *limits;
        if let Some((line, shape)) = self.balanced {
            let state = tree.state.downcast_mut::<Balanced>();
            let given = limits.max().width;
            if state.given != given || state.size != shape.size || state.line != line {
                *state = Balanced {
                    line: line.to_owned(),
                    given,
                    size: shape.size,
                    width: balanced_width(line, shape.size, shape.line_height, shape.font, given),
                };
            }
            limits = limits.max_width(state.width);
        }
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &limits)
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
        let color = self.override_color.unwrap_or(style.text_color);
        for (strip, strength) in strips(layout.bounds(), *viewport, |share| {
            lyrics_mask(share, self.fade_top)
        }) {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &renderer::Style {
                    text_color: color.scale_alpha(strength),
                },
                layout,
                cursor,
                &strip,
            );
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

/// Exact `--shadow-sleeve` elevation from `tokens.css`.
/// `--shadow-float`.
fn sleeve_shadow(palette: Palette) -> Shadow {
    let (strength, offset, blur_radius) = if palette.dark {
        (0.5, 18.0, 50.0)
    } else {
        (0.2, 16.0, 44.0)
    };
    Shadow {
        color: Color::BLACK.scale_alpha(strength),
        offset: Vector::new(0.0, offset),
        blur_radius,
    }
}

fn sleeve_button_style(
    palette: Palette,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let shadow = sleeve_shadow(palette);

    move |_theme, _status| button::Style {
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
    use ytmusic_audio::VideoScreen;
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
    fn a_song_can_be_put_between_what_is_still_to_come() {
        let queued = |is_automix| QueueItem {
            track: sample_track(),
            set_video_id: None,
            counterpart_id: None,
            is_automix,
        };
        let queue: Vec<_> = [false, false, false, false, true].map(queued).into();
        let own = OwnSongs::of(&queue, Some(1));
        assert_eq!(own, OwnSongs { from: 2, to: 4 });

        let at = |place| Some((DropTarget::Queue(place), DropTarget::Queue(place + 1)));
        let nothing = Some((DropTarget::Cover, DropTarget::Cover));
        assert_eq!(own.targets(0, Some(1)), nothing);
        let next = DropTarget::Queue(2);
        assert_eq!(own.targets(1, Some(1)), Some((next.clone(), next)));
        assert_eq!(own.targets(2, Some(1)), at(2));
        assert_eq!(own.targets(3, Some(1)), at(3));
        assert_eq!(own.targets(4, Some(1)), nothing);

        // Every place is shown by one row
        let color = Color::WHITE;
        for (target, mark) in [
            (DropTarget::Queue(2), (2, Mark::Before(color))),
            (DropTarget::Queue(3), (3, Mark::Before(color))),
            (DropTarget::Queue(4), (3, Mark::After(color))),
            (DropTarget::QueueEnd, (3, Mark::After(color))),
        ] {
            let shown: Vec<_> = (0..5)
                .filter_map(|place| Some((place, own.mark(place, &target, color)?)))
                .collect();
            assert_eq!(shown, [mark]);
        }

        let none = OwnSongs::of(&queue, Some(3));
        assert!(none.is_empty() && none.first().is_none());
        assert_eq!(none.targets(4, Some(3)), None);
        assert_eq!(none.mark(3, &DropTarget::QueueEnd, color), None);
        assert!(OwnSongs::of(&[], None).is_empty());
        assert_eq!(OwnSongs::of(&queue, None), OwnSongs { from: 0, to: 4 });
    }

    #[test]
    fn pure_helpers_format_offset_codec_and_width_cleanly() {
        assert_eq!(clamp_panel_width(120.0), 332.0);
        assert_eq!(clamp_panel_width(344.0), 344.0);
        assert_eq!(clamp_panel_width(600.0), 520.0);
        assert_eq!(clamp_panel_width(f32::NAN), 348.0);

        let mut state = UiState {
            viewport_w: 1920.0,
            ..UiState::default()
        };
        resize(&mut state.config.appearance, 500.0);
        sidebar::resize(&mut state.config.appearance, 400.0);
        assert_eq!(current_width(&state), 500.0);
        state.viewport_w = 1200.0;
        assert_eq!(current_width(&state), 440.0);
        state.viewport_w = 1100.0;
        assert_eq!(current_width(&state), 340.0);
        assert_eq!(sidebar::current_width(&state), 400.0);
        state.viewport_w = 1080.0;
        assert_eq!(current_width(&state), PANEL_MIN_WIDTH);
        assert_eq!(sidebar::current_width(&state), 388.0);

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
            state.video = Some(VideoScreen::still(4, 2, vec![128; 12]));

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
            let _ = lyrics_pane(&state, stage_palette, true);
        }
    }

    #[test]
    fn the_scroll_bar_of_the_lyrics_is_hidden() {
        for dark in [true, false] {
            let palette = Palette::build(theme::Seed::DEFAULT, dark);
            let iced_theme = palette.iced_theme();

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
    fn lyrics_fade_as_the_mask_says() {
        for (share, small, large) in [
            (0.0, 1.0, 0.0),
            (0.11, 1.0, 0.5),
            (0.5, 1.0, 1.0),
            (0.79, 0.5, 0.75),
            (0.9, 0.0, 0.357),
            (1.0, 0.0, 0.0),
        ] {
            assert!((lyrics_mask(share, false) - small).abs() < 0.01, "{share}");
            assert!((lyrics_mask(share, true) - large).abs() < 0.01, "{share}");
        }
    }
}

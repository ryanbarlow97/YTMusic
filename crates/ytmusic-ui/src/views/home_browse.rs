//! Unified Home, Explore, New Releases, Charts, Moods and Genres, and History
//! browsing view plus the shared section renderer reused by Artist, Library,
//! and Search views.

use chrono::{Local, Timelike};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, button, column, container, row, scrollable, space, text};
use iced::{Background, Border, Color, Element, Length, Padding, Theme};
use ytmusic_core::{
    Item, LikeStatus, Page, Route, Section, SectionLayout, WatchEndpoint, normalize_playlist_id,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::cards::{
    CardActions, card, card_grid, card_shelf, feature_card, mood_tile, quick_tile, section_header,
};
use crate::widgets::media::{chips_bar, empty_state, skeleton_cards, skeleton_rows};
use crate::widgets::track_table::{
    SortDir, TrackRowCallbacks, TrackRowState, TrackSort, TrackTableConfig, track_table,
};

const PAGE_PAD_X: f32 = 32.0;
const PAGE_PAD_TOP: f32 = 28.0;
const PAGE_PAD_BOTTOM: f32 = 72.0;

const DEFAULT_VIEWPORT_WIDTH: f32 = 1380.0;
const DEFAULT_SIDEBAR_WIDTH: f32 = 248.0;
const SLIM_SIDEBAR_WIDTH: f32 = 72.0;
const DEFAULT_PANEL_WIDTH: f32 = 344.0;

const CARD_WIDTH: f32 = 168.0;
const SHELF_SPACING: f32 = 12.0;
const GRID_SPACING: f32 = 12.0;
const GRID_COL_STRIDE: f32 = 188.0;
const TILE_SPACING: f32 = 12.0;
const MAX_QUICK_PICK_TILES: usize = 12;

/// Unified browse view for `Home`, `Explore`, `NewReleases`, `Charts`, `Moods`,
/// and `History`.
///
/// Renders a clean, open 34px ExtraBold editorial page header across every
/// browse route, friendly offline empty states, borderless skeleton
/// placeholders, error notices with retry actions, horizontal filter chips,
/// all catalog section layouts with a spacious 28px vertical rhythm, and
/// borderless continuation pagination.
pub fn home_browse_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let p = state.palette;
    let heading = page_heading(state);
    let header = build_page_header(state, heading, p);

    // 1. Offline mode friendly state when no cached page is available.
    if state.config.downloads.offline_mode && state.current_page.is_none() {
        let open_downloads_btn = button(
            row![
                icons::download(15.0, p.on_accent),
                text("Open Downloads")
                    .size(14.0)
                    .font(theme::FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([10.0_f32, 18.0_f32]))
        .style(theme::accent_button_style(p))
        .on_press(UiMessage::Navigate(Route::Downloads {
            collection_id: None,
        }));

        let go_online_btn = button(
            row![
                icons::wifi(15.0, p.ink),
                text("Turn off Offline mode")
                    .size(14.0)
                    .font(theme::FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([10.0_f32, 18.0_f32]))
        .style(theme::secondary_button_style(p))
        .on_press(UiMessage::ToggleOfflineMode(false));

        let actions: Element<'a, UiMessage> = row![open_downloads_btn, go_online_btn]
            .spacing(10.0)
            .align_y(Vertical::Center)
            .wrap()
            .vertical_spacing(8.0)
            .into();

        let offline_body = empty_state(
            icons::wifi_off(28.0, p.ink2),
            "You're offline",
            "Turn off Offline mode to browse YouTube Music, or listen to your Downloads.",
            Some(actions),
            p,
        );

        return Column::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .push(padded_header(header))
            .push(offline_body)
            .into();
    }

    let error_msg = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // 2. Empty state when there is nothing to display (no error, not loading).
    if !state.page_loading && error_msg.is_none() {
        match state.current_page.as_ref() {
            Some(page) if page.sections.is_empty() => {
                let mut full_col = Column::new()
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .push(padded_header(header));

                if !page.chips.is_empty() {
                    full_col = full_col.push(
                        container(chips_bar(&page.chips, p, |_, chip| {
                            UiMessage::SelectChip(chip.browse.clone())
                        }))
                        .width(Length::Fill)
                        .padding(Padding {
                            top: 20.0,
                            right: PAGE_PAD_X,
                            bottom: 0.0,
                            left: PAGE_PAD_X,
                        }),
                    );
                }

                full_col = full_col.push(build_empty_browse_state(state, p));
                return full_col.into();
            }
            None => {
                return Column::new()
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .push(padded_header(header))
                    .push(build_empty_browse_state(state, p))
                    .into();
            }
            Some(_) => {}
        }
    }

    // 3. Scrollable page body (editorial header, tiles, chips, sections, pagination).
    let mut content = Column::new().width(Length::Fill).spacing(28.0).push(header);

    if state.config.downloads.offline_mode {
        content = content.push(build_offline_cached_banner(p));
    }

    if let Some(err) = error_msg {
        content = content.push(build_error_banner(err, p));
    }

    match state.current_page.as_ref() {
        Some(page) => {
            let home_unfiltered =
                matches!(state.route, Route::Home) && !page.chips.iter().any(|c| c.selected);
            let leading_quick_picks = if home_unfiltered {
                page.sections
                    .iter()
                    .position(|s| !s.items.is_empty() || s.layout == SectionLayout::Message)
                    .filter(|&idx| {
                        page.sections[idx].layout == SectionLayout::Tracks
                            && !page.sections[idx].items.is_empty()
                    })
            } else {
                None
            };

            if let Some(qp_idx) = leading_quick_picks {
                content =
                    content.push(render_quick_picks_section(state, &page.sections[qp_idx], p));

                if !page.chips.is_empty() {
                    content = content.push(chips_bar(&page.chips, p, |_, chip| {
                        UiMessage::SelectChip(chip.browse.clone())
                    }));
                }

                let remaining = &page.sections[qp_idx + 1..];
                if !remaining.is_empty() {
                    content = content.push(render_sections(state, remaining, false));
                }
            } else {
                if !page.chips.is_empty() {
                    content = content.push(chips_bar(&page.chips, p, |_, chip| {
                        UiMessage::SelectChip(chip.browse.clone())
                    }));
                }

                if page.sections.is_empty() && state.page_loading {
                    content = content.push(build_loading_skeleton(p));
                } else if !page.sections.is_empty() {
                    let compact_first_tracks = matches!(state.route, Route::Home);
                    content =
                        content.push(render_sections(state, &page.sections, compact_first_tracks));
                }
            }

            if page.continuation.is_some() {
                content = content.push(build_load_more_button(state.collection.loading_more, p));
            }
        }
        None => {
            if state.page_loading {
                content = content.push(build_loading_skeleton(p));
            }
        }
    }

    scrollable(container(content).width(Length::Fill).padding(Padding {
        top: PAGE_PAD_TOP,
        right: PAGE_PAD_X,
        bottom: PAGE_PAD_BOTTOM,
        left: PAGE_PAD_X,
    }))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::subtle_scrollable_style(p))
    .into()
}

/// Renders an ordered list of catalog [`Section`] values using the appropriate
/// layout for each [`SectionLayout`] variant.
///
/// Designed for reuse across Home/Explore/Charts/Moods/History as well as
/// Artist and Search views. When `compact_first_tracks` is `true`, the first
/// non-empty [`SectionLayout::Tracks`] section (e.g. Home's `"Quick picks"`)
/// renders as a 2- or 3-column grid of stationary [`quick_tile`] items (up to
/// 12 tiles); all subsequent or non-compact track sections render using the
/// unified [`track_table`].
pub fn render_sections<'a>(
    state: &'a UiState,
    sections: &'a [Section],
    compact_first_tracks: bool,
) -> Element<'a, UiMessage> {
    let p = state.palette;
    let mut blocks: Vec<Element<'a, UiMessage>> = Vec::with_capacity(sections.len());
    let mut compacted_tracks = false;

    for (section_idx, section) in sections.iter().enumerate() {
        let block = match section.layout {
            SectionLayout::Message => render_message_section(section, p),
            SectionLayout::Feature => render_feature_section(state, section, p),
            SectionLayout::Tracks => {
                if section.items.is_empty() {
                    None
                } else if compact_first_tracks && !compacted_tracks {
                    compacted_tracks = true;
                    Some(render_quick_picks_section(state, section, p))
                } else {
                    Some(render_tracks_section(state, section, p))
                }
            }
            SectionLayout::Cards => {
                if section.items.is_empty() {
                    None
                } else {
                    Some(render_cards_shelf_section(state, section, p))
                }
            }
            SectionLayout::Grid => {
                if section.items.is_empty() {
                    None
                } else {
                    Some(render_cards_grid_section(state, section, p))
                }
            }
            SectionLayout::Moods => {
                if section.items.is_empty() {
                    None
                } else {
                    Some(render_moods_section(state, section, section_idx, p))
                }
            }
        };

        if let Some(el) = block {
            blocks.push(el);
        }
    }

    if blocks.is_empty() {
        return space().height(Length::Fixed(0.0)).into();
    }

    Column::with_children(blocks)
        .spacing(28.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Header, Loading, Error, Offline & Pagination Builders
// ---------------------------------------------------------------------------

fn greeting_for_hour(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

fn page_heading(state: &UiState) -> &str {
    match &state.route {
        Route::Home => greeting_for_hour(Local::now().hour()),
        Route::Explore => "Explore",
        Route::NewReleases => "New releases",
        Route::Charts => "Charts",
        Route::Moods => "Moods and genres",
        Route::History => "History",
        _ => state
            .current_page
            .as_ref()
            .and_then(|page| page.header.as_ref())
            .map(|h| h.title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("Browse"),
    }
}

fn editorial_heading_size(heading: &str) -> f32 {
    const MAX_SIZE: f32 = 34.0;
    const MIN_SIZE: f32 = 26.0;

    let chars = heading.trim().chars().count();
    if chars <= 26 {
        return MAX_SIZE;
    }

    let t = ((chars - 26) as f32 / 48.0).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powf(1.3);
    let raw = MAX_SIZE - (MAX_SIZE - MIN_SIZE) * eased;
    ((raw * 2.0).round() * 0.5).clamp(MIN_SIZE, MAX_SIZE)
}

fn build_page_header<'a>(
    state: &'a UiState,
    heading: &'a str,
    p: Palette,
) -> Element<'a, UiMessage> {
    let title_el = text(heading)
        .size(editorial_heading_size(heading))
        .font(theme::FONT_EXTRABOLD)
        .line_height(1.04_f32)
        .color(p.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph);

    if state.page_loading && state.current_page.is_some() {
        return Row::new()
            .spacing(12.0)
            .align_y(Vertical::Bottom)
            .width(Length::Fill)
            .push(container(title_el).width(Length::Fill))
            .push(
                text("Updating…")
                    .size(12.5)
                    .color(p.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .into();
    }

    container(title_el).width(Length::Fill).into()
}

fn padded_header<'a>(header: Element<'a, UiMessage>) -> Element<'a, UiMessage> {
    container(header)
        .width(Length::Fill)
        .padding(Padding {
            top: PAGE_PAD_TOP,
            right: PAGE_PAD_X,
            bottom: 0.0,
            left: PAGE_PAD_X,
        })
        .into()
}

fn build_loading_skeleton<'a>(p: Palette) -> Element<'a, UiMessage> {
    Column::new()
        .width(Length::Fill)
        .spacing(28.0)
        .push(skeleton_cards(6, p))
        .push(skeleton_rows(4, p))
        .into()
}

fn build_error_banner<'a>(err: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let try_again_btn = button(
        row![
            icons::refresh(13.0, p.ink),
            text("Try again")
                .size(13.0)
                .font(theme::FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([7.0_f32, 14.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::RefreshPage);

    let copy = column![
        text("Couldn't load this page")
            .size(14.0)
            .font(theme::FONT_SEMIBOLD)
            .line_height(1.25)
            .color(p.ink)
            .shaping(text::Shaping::Auto),
        text(err)
            .size(13.0)
            .line_height(1.35)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(3.0)
    .width(Length::Fill);

    let content = row![icons::alert(18.0, p.danger), copy, try_again_btn]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    container(content)
        .width(Length::Fill)
        .padding(Padding::from([12.0_f32, 16.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.danger.scale_alpha(if p.dark {
                0.14
            } else {
                0.08
            }))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn build_offline_cached_banner<'a>(p: Palette) -> Element<'a, UiMessage> {
    let go_online_btn = button(
        text("Go online")
            .size(13.0)
            .font(theme::FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([7.0_f32, 14.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::ToggleOfflineMode(false));

    let downloads_btn = button(
        text("Downloads")
            .size(13.0)
            .font(theme::FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([7.0_f32, 14.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let content = row![
        icons::wifi_off(16.0, p.ink2),
        text("Offline mode — showing cached content.")
            .size(13.5)
            .color(p.ink2)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto),
        downloads_btn,
        go_online_btn,
    ]
    .spacing(10.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(content)
        .width(Length::Fill)
        .padding(Padding::from([12.0_f32, 16.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.ink.scale_alpha(0.07))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn build_empty_browse_state<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    if matches!(state.route, Route::History) {
        if !state.account.signed_in {
            let sign_in_btn = button(
                row![
                    icons::log_in(15.0, p.on_accent),
                    text("Sign in")
                        .size(14.0)
                        .font(theme::FONT_SEMIBOLD)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(8.0)
                .align_y(Vertical::Center),
            )
            .padding(Padding::from([10.0_f32, 20.0_f32]))
            .style(theme::accent_button_style(p))
            .on_press(UiMessage::OpenSignInModal);

            return empty_state(
                icons::clock(28.0, p.ink2),
                "Sign in to see your history",
                "Your recently played songs and videos across YouTube Music appear here when signed in.",
                Some(sign_in_btn.into()),
                p,
            );
        }

        return empty_state(
            icons::clock(28.0, p.ink2),
            "No listening history yet",
            "Tracks you play on YouTube Music will show up here.",
            None,
            p,
        );
    }

    let refresh_btn = button(
        row![
            icons::refresh(14.0, p.ink),
            text("Refresh")
                .size(14.0)
                .font(theme::FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([10.0_f32, 20.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::RefreshPage);

    empty_state(
        icons::music(28.0, p.ink2),
        "Nothing to show here yet",
        "Try refreshing this page or picking another category.",
        Some(refresh_btn.into()),
        p,
    )
}

fn build_load_more_button<'a>(loading_more: bool, p: Palette) -> Element<'a, UiMessage> {
    let label = if loading_more {
        "Loading…"
    } else {
        "Load more"
    };

    let pill = button(
        container(
            text(label)
                .size(14.0)
                .font(theme::FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 24.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press_maybe((!loading_more).then_some(UiMessage::LoadMorePage));

    container(pill)
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 4.0,
            left: 0.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Per-Layout Section Renderers
// ---------------------------------------------------------------------------

fn wrap_with_section_header<'a>(
    section: &'a Section,
    body: Element<'a, UiMessage>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let title = section
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let strapline = section
        .strapline
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let on_more = section
        .more
        .as_ref()
        .map(|target| UiMessage::OpenBrowse(target.clone()));

    if title.is_none() && strapline.is_none() && on_more.is_none() {
        return body;
    }

    let header = section_header(strapline, title.unwrap_or(""), None, on_more, p);

    Column::new()
        .spacing(14.0)
        .width(Length::Fill)
        .push(header)
        .push(body)
        .into()
}

fn render_quick_picks_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let cols = quick_picks_columns(state);
    let context_items = playable_context(&section.items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let tiles: Vec<Element<'a, UiMessage>> = section
        .items
        .iter()
        .take(MAX_QUICK_PICK_TILES)
        .map(|item| {
            let is_current = is_item_current(state, item);
            let is_playing = is_current && state.is_playing();
            let on_play = if is_current {
                UiMessage::TogglePlayPause
            } else {
                play_message_for_track(item, context_items.clone(), fallback_pl)
            };
            quick_tile(
                item,
                is_current,
                is_playing,
                &state.images,
                p,
                on_play,
                menu_message(item),
            )
        })
        .collect();

    let grid = card_grid(tiles, cols, TILE_SPACING);
    wrap_with_section_header(section, grid, p)
}

fn render_tracks_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let numbered = matches!(state.route, Route::Charts | Route::Browse { .. });
    let table = render_track_table(state, &section.items, numbered);
    wrap_with_section_header(section, table, p)
}

fn render_track_table<'a>(
    state: &'a UiState,
    items: &'a [Item],
    numbered: bool,
) -> Element<'a, UiMessage> {
    let show_album = items
        .iter()
        .any(|i| i.album.as_ref().is_some_and(|a| !a.text.trim().is_empty()));
    let show_plays = items
        .iter()
        .any(|i| i.plays.as_deref().is_some_and(|s| !s.trim().is_empty()));

    let config = TrackTableConfig {
        numbered,
        show_cover: true,
        show_album,
        show_plays,
        sortable: false,
        sort: TrackSort::Default,
        dir: SortDir::Asc,
    };

    let context_items = playable_context(items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let callbacks = TrackRowCallbacks::new(
        move |_idx, item| {
            if item_video_id(item).is_some_and(|id| state.is_track_current(id)) {
                UiMessage::TogglePlayPause
            } else {
                play_message_for_track(item, context_items.clone(), fallback_pl)
            }
        },
        move |_idx, item| {
            let vid = item_video_id(item)?;
            let fallback = item.like_status.unwrap_or(LikeStatus::Unknown);
            let current = state.effective_like(vid, fallback);
            let next = if current == LikeStatus::Like {
                LikeStatus::Indifferent
            } else {
                LikeStatus::Like
            };
            Some(UiMessage::ToggleLikeVideo(vid.to_owned(), next))
        },
        |target| UiMessage::OpenBrowse(target.clone()),
        |target| UiMessage::OpenBrowse(target.clone()),
        |_idx, item| menu_message(item),
        UiMessage::CollectionSortClicked,
    );

    track_table(
        items,
        None,
        config,
        &state.images,
        state.palette,
        move |_idx, item| {
            let vid = item_video_id(item);
            let is_current = vid.is_some_and(|id| state.is_track_current(id));
            let is_downloaded = vid.is_some_and(|id| state.is_track_downloaded(id));
            let download_progress = vid.and_then(|id| state.track_download_progress(id));
            let fallback_like = item.like_status.unwrap_or(LikeStatus::Unknown);
            let effective_like = vid
                .map(|id| state.effective_like(id, fallback_like))
                .unwrap_or(fallback_like);

            TrackRowState {
                is_current,
                is_playing: is_current && state.is_playing(),
                is_downloaded,
                is_downloading: download_progress.is_some(),
                download_progress,
                is_liked: effective_like == LikeStatus::Like,
                is_selected: false,
                phase: state.anim_time,
            }
        },
        callbacks,
    )
}

fn render_cards_shelf_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let context_items = playable_context(&section.items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let cards: Vec<Element<'a, UiMessage>> = section
        .items
        .iter()
        .map(|item| build_item_card(state, item, CARD_WIDTH, &context_items, fallback_pl, p))
        .collect();

    let shelf = card_shelf(cards, SHELF_SPACING);
    wrap_with_section_header(section, shelf, p)
}

fn render_cards_grid_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let cols = grid_columns(state);
    let width = grid_card_width(state, cols);
    let context_items = playable_context(&section.items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let cards: Vec<Element<'a, UiMessage>> = section
        .items
        .iter()
        .map(|item| build_item_card(state, item, width, &context_items, fallback_pl, p))
        .collect();

    let grid = card_grid(cards, cols, GRID_SPACING);
    wrap_with_section_header(section, grid, p)
}

fn render_moods_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    section_idx: usize,
    p: Palette,
) -> Element<'a, UiMessage> {
    let cols = mood_columns(state);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let tiles: Vec<Element<'a, UiMessage>> = section
        .items
        .iter()
        .enumerate()
        .map(|(item_idx, item)| {
            let on_open = open_message_for_item(item, &[], fallback_pl, false);
            mood_tile(item, section_idx.saturating_mul(7) + item_idx, p, on_open)
        })
        .collect();

    let grid = card_grid(tiles, cols, TILE_SPACING);
    wrap_with_section_header(section, grid, p)
}

fn render_feature_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Option<Element<'a, UiMessage>> {
    let top = section.items.first()?;
    let dark = Palette::forced_dark(p.seed);
    let context_items = playable_context(&section.items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let is_current = is_item_current(state, top);
    let is_playing = is_current && state.is_playing();
    let on_open = open_message_for_item(top, &context_items, fallback_pl, is_current);
    let on_play = play_action_for_item(top, &context_items, fallback_pl, is_current);

    let hero = feature_card(
        top,
        is_current,
        is_playing,
        &state.images,
        dark,
        on_open,
        on_play,
        menu_message(top),
    );

    let body: Element<'a, UiMessage> = if section.items.len() > 1 {
        let extras = &section.items[1..];
        let sub_el: Element<'a, UiMessage> = if extras
            .iter()
            .any(|i| i.kind.is_playable_track() || i.video_id.is_some())
        {
            render_track_table(state, extras, false)
        } else {
            let sub_context = playable_context(extras);
            let sub_cards: Vec<Element<'a, UiMessage>> = extras
                .iter()
                .map(|item| build_item_card(state, item, CARD_WIDTH, &sub_context, fallback_pl, p))
                .collect();
            card_shelf(sub_cards, SHELF_SPACING)
        };

        Column::new()
            .spacing(12.0)
            .width(Length::Fill)
            .push(hero)
            .push(sub_el)
            .into()
    } else {
        hero
    };

    Some(wrap_with_section_header(section, body, p))
}

fn render_message_section<'a>(section: &'a Section, p: Palette) -> Option<Element<'a, UiMessage>> {
    let strapline = section
        .strapline
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title = section
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let body = section
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if strapline.is_none() && title.is_none() && body.is_none() {
        return None;
    }

    let mut copy = Column::new().spacing(4.0).width(Length::Fill);

    if let Some(strap) = strapline {
        copy = copy.push(
            text(strap)
                .size(12.0)
                .font(theme::FONT_SEMIBOLD)
                .line_height(1.25)
                .color(p.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    if let Some(heading) = title {
        copy = copy.push(
            text(heading)
                .size(15.0)
                .font(theme::FONT_SEMIBOLD)
                .line_height(1.3)
                .color(p.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    if let Some(msg) = body {
        copy = copy.push(
            text(msg)
                .size(14.0)
                .line_height(1.5)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    let mut banner_row = Row::new()
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(icons::info(17.0, p.ink2))
        .push(copy);

    if let Some(target) = section.more.as_ref() {
        banner_row = banner_row.push(icons::chevron_right(16.0, p.accent));

        return Some(
            button(banner_row)
                .width(Length::Fill)
                .padding(Padding::from([14.0_f32, 16.0_f32]))
                .style(info_banner_button_style(p))
                .on_press(UiMessage::OpenBrowse(target.clone()))
                .into(),
        );
    }

    Some(
        container(banner_row)
            .width(Length::Fill)
            .padding(Padding::from([14.0_f32, 16.0_f32]))
            .style(move |_theme: &Theme| container::Style {
                text_color: Some(p.ink),
                background: Some(Background::Color(p.ink.scale_alpha(0.06))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 14.0.into(),
                },
                ..container::Style::default()
            })
            .into(),
    )
}

fn info_banner_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        };
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.06))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.11))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.16))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.04))),
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Card, Playback, Identity & Responsive Geometry Helpers
// ---------------------------------------------------------------------------

fn build_item_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    width: f32,
    context_items: &[Item],
    fallback_playlist_id: Option<&str>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let is_current = is_item_current(state, item);
    let is_playing = is_current && state.is_playing();
    let is_downloaded = is_item_downloaded(state, item);

    let on_open = open_message_for_item(item, context_items, fallback_playlist_id, is_current);
    let on_play = play_action_for_item(item, context_items, fallback_playlist_id, is_current);

    card(
        item,
        width,
        is_current,
        is_playing,
        is_downloaded,
        &state.images,
        p,
        CardActions {
            on_open,
            on_play,
            on_menu: Some(menu_message(item)),
        },
    )
}

fn item_video_id(item: &Item) -> Option<&str> {
    item.video_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            item.play
                .as_ref()
                .and_then(|ep| ep.video_id.as_deref())
                .filter(|id| !id.is_empty())
        })
}

fn item_playlist_id(item: &Item) -> Option<&str> {
    item.playlist_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            item.play
                .as_ref()
                .and_then(|ep| ep.playlist_id.as_deref())
                .filter(|id| !id.is_empty())
        })
}

fn page_header_playlist_id(page: Option<&Page>) -> Option<&str> {
    page.and_then(|p| p.header.as_ref())
        .and_then(|h| h.playlist_id.as_deref())
        .filter(|id| !id.is_empty())
}

fn is_item_current(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item) {
        return state.is_track_current(vid);
    }
    if let (Some(active_pl), Some(item_pl)) =
        (state.player.playlist_id.as_deref(), item_playlist_id(item))
    {
        return normalize_playlist_id(active_pl) == normalize_playlist_id(item_pl);
    }
    false
}

fn is_item_downloaded(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item) {
        return state.is_track_downloaded(vid);
    }
    if let Some(browse) = item.browse.as_ref()
        && state.downloads.collections.contains_key(&browse.id)
    {
        return true;
    }
    if let Some(pl) = item_playlist_id(item) {
        let norm = normalize_playlist_id(pl);
        if state.downloads.collections.contains_key(pl)
            || state.downloads.collections.contains_key(norm)
        {
            return true;
        }
    }
    false
}

fn playable_context(items: &[Item]) -> Vec<Item> {
    items
        .iter()
        .filter(|item| {
            !item.unavailable && (item.kind.is_playable_track() || item.video_id.is_some())
        })
        .cloned()
        .collect()
}

fn play_message_for_track(
    item: &Item,
    context_items: Vec<Item>,
    fallback_playlist_id: Option<&str>,
) -> UiMessage {
    if item.unavailable {
        return UiMessage::Noop;
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        let playlist_id = item_playlist_id(item)
            .or(fallback_playlist_id)
            .map(str::to_owned);
        return UiMessage::PlayItem {
            item: item.clone(),
            context_items,
            playlist_id,
        };
    }
    if let Some(ep) = item.play.as_ref() {
        return UiMessage::PlayWatchEndpoint(ep.clone());
    }
    if let Some(target) = item.browse.as_ref() {
        return UiMessage::OpenBrowse(target.clone());
    }
    UiMessage::Noop
}

fn play_action_for_item(
    item: &Item,
    context_items: &[Item],
    fallback_playlist_id: Option<&str>,
    is_current: bool,
) -> Option<UiMessage> {
    if item.unavailable {
        return None;
    }
    if is_current {
        return Some(UiMessage::TogglePlayPause);
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        return Some(play_message_for_track(
            item,
            context_items.to_vec(),
            fallback_playlist_id,
        ));
    }
    if let Some(ep) = item.play.as_ref() {
        return Some(UiMessage::PlayWatchEndpoint(ep.clone()));
    }
    if let Some(ep) = item.shuffle.as_ref() {
        return Some(UiMessage::PlayWatchEndpoint(ep.clone()));
    }
    if let Some(ep) = item.radio.as_ref() {
        return Some(UiMessage::StartRadio(ep.clone()));
    }
    if let Some(pid) = item_playlist_id(item) {
        return Some(UiMessage::PlayWatchEndpoint(WatchEndpoint {
            video_id: None,
            playlist_id: Some(normalize_playlist_id(pid).to_owned()),
            params: None,
            index: None,
        }));
    }
    if let Some(browse) = item.browse.as_ref()
        && browse.id.starts_with("VL")
    {
        return Some(UiMessage::PlayWatchEndpoint(WatchEndpoint {
            video_id: None,
            playlist_id: Some(normalize_playlist_id(&browse.id).to_owned()),
            params: None,
            index: None,
        }));
    }
    item_playlist_id(item).map(|pl| {
        UiMessage::PlayWatchEndpoint(WatchEndpoint {
            video_id: None,
            playlist_id: Some(pl.to_owned()),
            params: None,
            index: None,
        })
    })
}

fn open_message_for_item(
    item: &Item,
    context_items: &[Item],
    fallback_playlist_id: Option<&str>,
    is_current: bool,
) -> UiMessage {
    if let Some(target) = item.browse.as_ref() {
        return UiMessage::OpenBrowse(target.clone());
    }
    if item.unavailable {
        return UiMessage::Noop;
    }
    if is_current {
        return UiMessage::TogglePlayPause;
    }
    if item.kind.is_playable_track() || item.video_id.is_some() {
        return play_message_for_track(item, context_items.to_vec(), fallback_playlist_id);
    }
    if let Some(ep) = item.play.as_ref() {
        return UiMessage::PlayWatchEndpoint(ep.clone());
    }
    UiMessage::Noop
}

fn menu_message(item: &Item) -> UiMessage {
    UiMessage::OpenItemContextMenu {
        item: item.clone(),
        anchor_x: 0.0,
        anchor_y: 0.0,
    }
}

fn main_pane_width(state: &UiState) -> f32 {
    let viewport = if state.viewport_w.is_finite() && state.viewport_w > 0.0 {
        state.viewport_w
    } else {
        DEFAULT_VIEWPORT_WIDTH
    };
    let sidebar = if state.config.appearance.sidebar_slim {
        SLIM_SIDEBAR_WIDTH
    } else if state.config.appearance.sidebar_width.is_finite()
        && state.config.appearance.sidebar_width > 0.0
    {
        state.config.appearance.sidebar_width
    } else {
        DEFAULT_SIDEBAR_WIDTH
    };
    let panel = if state.config.appearance.panel_open {
        if state.config.appearance.panel_width.is_finite()
            && state.config.appearance.panel_width > 0.0
        {
            state.config.appearance.panel_width
        } else {
            DEFAULT_PANEL_WIDTH
        }
    } else {
        0.0
    };

    (viewport - sidebar - panel).max(320.0)
}

fn grid_columns(state: &UiState) -> usize {
    ((main_pane_width(state) / GRID_COL_STRIDE).floor() as usize).clamp(2, 7)
}

fn grid_card_width(state: &UiState, cols: usize) -> f32 {
    let inner_w = (main_pane_width(state) - PAGE_PAD_X * 2.0).max(280.0);
    let gaps = GRID_SPACING * (cols.saturating_sub(1) as f32);
    let max_fit = ((inner_w - gaps) / (cols.max(1) as f32)).floor();
    CARD_WIDTH.min(max_fit).max(132.0)
}

fn quick_picks_columns(state: &UiState) -> usize {
    let inner_w = (main_pane_width(state) - PAGE_PAD_X * 2.0).max(280.0);
    if inner_w >= 920.0 { 3 } else { 2 }
}

fn mood_columns(state: &UiState) -> usize {
    ((main_pane_width(state) / 220.0).floor() as usize).clamp(3, 5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{BrowseTarget, Chip, Header, ItemKind, Link};

    fn sample_track(idx: usize) -> Item {
        Item {
            key: format!("track:{idx}"),
            kind: ItemKind::Song,
            title: format!("Track {idx}"),
            artists: vec![Link {
                text: "Artist Name".to_owned(),
                browse: Some(BrowseTarget {
                    id: "UCartist1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Sample Album".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_album1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            details: Vec::new(),
            thumbs: Vec::new(),
            duration: Some("3:24".to_owned()),
            plays: Some("12M plays".to_owned()),
            explicit: idx % 3 == 0,
            unavailable: false,
            video_id: Some(format!("vid_{idx}")),
            playlist_id: Some("PL_test".to_owned()),
            set_video_id: None,
            play: Some(WatchEndpoint {
                video_id: Some(format!("vid_{idx}")),
                playlist_id: Some("PL_test".to_owned()),
                params: None,
                index: Some(idx),
            }),
            shuffle: None,
            radio: None,
            browse: None,
            like_status: Some(LikeStatus::Indifferent),
            in_library: None,
            library_tokens: None,
        }
    }

    fn sample_album(idx: usize) -> Item {
        Item {
            key: format!("album:{idx}"),
            kind: ItemKind::Album,
            title: format!("Album {idx}"),
            artists: vec![Link {
                text: "Artist Name".to_owned(),
                browse: None,
            }],
            album: None,
            details: Vec::new(),
            thumbs: Vec::new(),
            duration: None,
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: None,
            playlist_id: Some(format!("OLAK5uy_{idx}")),
            set_video_id: None,
            play: Some(WatchEndpoint {
                video_id: None,
                playlist_id: Some(format!("OLAK5uy_{idx}")),
                params: None,
                index: None,
            }),
            shuffle: None,
            radio: None,
            browse: Some(BrowseTarget {
                id: format!("MPREb_{idx}"),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            like_status: None,
            in_library: None,
            library_tokens: None,
        }
    }

    fn sample_mood(idx: usize, title: &str) -> Item {
        Item {
            key: format!("mood:{idx}"),
            kind: ItemKind::Mood,
            title: title.to_owned(),
            artists: Vec::new(),
            album: None,
            details: Vec::new(),
            thumbs: Vec::new(),
            duration: None,
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: None,
            playlist_id: None,
            set_video_id: None,
            play: None,
            shuffle: None,
            radio: None,
            browse: Some(BrowseTarget {
                id: "FEmusic_moods_and_genres_category".to_owned(),
                params: Some(format!("mood_{idx}")),
                kind: Some(ItemKind::Mood),
            }),
            like_status: None,
            in_library: None,
            library_tokens: None,
        }
    }

    fn sample_full_page() -> Page {
        let quick_tracks: Vec<Item> = (0..16).map(sample_track).collect();
        let chart_tracks: Vec<Item> = (100..105).map(sample_track).collect();
        let albums: Vec<Item> = (0..6).map(sample_album).collect();
        let moods = vec![
            sample_mood(0, "Chill"),
            sample_mood(1, "Focus"),
            sample_mood(2, "Workout"),
            sample_mood(3, "Commute"),
        ];
        let feature_items = vec![sample_album(99), sample_track(200), sample_track(201)];

        Page {
            header: None,
            chips: vec![
                Chip {
                    text: "Energize".to_owned(),
                    selected: true,
                    browse: BrowseTarget {
                        id: "FEmusic_home".to_owned(),
                        params: Some("energize".to_owned()),
                        kind: None,
                    },
                },
                Chip {
                    text: "Focus".to_owned(),
                    selected: false,
                    browse: BrowseTarget {
                        id: "FEmusic_home".to_owned(),
                        params: Some("focus".to_owned()),
                        kind: None,
                    },
                },
            ],
            sections: vec![
                Section {
                    key: "quick_picks".to_owned(),
                    title: Some("Quick picks".to_owned()),
                    strapline: Some("Start radio from a song".to_owned()),
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: quick_tracks,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "featured".to_owned(),
                    title: Some("Top result".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Feature,
                    items: feature_items,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "albums_shelf".to_owned(),
                    title: Some("New albums & singles".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Cards,
                    items: albums.clone(),
                    more: Some(BrowseTarget {
                        id: "FEmusic_new_releases_albums".to_owned(),
                        params: None,
                        kind: None,
                    }),
                    continuation: None,
                },
                Section {
                    key: "albums_grid".to_owned(),
                    title: Some("Recommended".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Grid,
                    items: albums,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "moods".to_owned(),
                    title: Some("Moods & genres".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Moods,
                    items: moods,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "top_songs".to_owned(),
                    title: Some("Top songs".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: chart_tracks,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "notice".to_owned(),
                    title: Some("About".to_owned()),
                    strapline: None,
                    text: Some("Curated picks based on your recent listening.".to_owned()),
                    layout: SectionLayout::Message,
                    items: Vec::new(),
                    more: None,
                    continuation: None,
                },
            ],
            continuation: Some("cont_token_1".to_owned()),
        }
    }

    #[test]
    fn greeting_covers_full_24h_cycle() {
        assert_eq!(greeting_for_hour(0), "Good evening");
        assert_eq!(greeting_for_hour(4), "Good evening");
        assert_eq!(greeting_for_hour(5), "Good morning");
        assert_eq!(greeting_for_hour(11), "Good morning");
        assert_eq!(greeting_for_hour(12), "Good afternoon");
        assert_eq!(greeting_for_hour(17), "Good afternoon");
        assert_eq!(greeting_for_hour(18), "Good evening");
        assert_eq!(greeting_for_hour(23), "Good evening");
    }

    #[test]
    fn page_headings_match_all_browse_routes() {
        let mut state = UiState {
            route: Route::Home,
            ..UiState::default()
        };
        assert!(matches!(
            page_heading(&state),
            "Good morning" | "Good afternoon" | "Good evening"
        ));

        state.route = Route::Explore;
        assert_eq!(page_heading(&state), "Explore");

        state.route = Route::NewReleases;
        assert_eq!(page_heading(&state), "New releases");

        state.route = Route::Charts;
        assert_eq!(page_heading(&state), "Charts");

        state.route = Route::Moods;
        assert_eq!(page_heading(&state), "Moods and genres");

        state.route = Route::History;
        assert_eq!(page_heading(&state), "History");

        state.route = Route::Browse {
            target: BrowseTarget {
                id: "FEmusic_moods_and_genres_category".to_owned(),
                params: None,
                kind: Some(ItemKind::Mood),
            },
        };
        state.current_page = Some(Page {
            header: Some(Header {
                kind: ItemKind::Mood,
                title: "Focus".to_owned(),
                subtitle: None,
                description: None,
                by: Vec::new(),
                by_thumbs: Vec::new(),
                facts: Vec::new(),
                thumbs: Vec::new(),
                playlist_id: None,
                play: None,
                shuffle: None,
                radio: None,
                editable: false,
                saved: None,
                channel: None,
            }),
            chips: Vec::new(),
            sections: Vec::new(),
            continuation: None,
        });
        assert_eq!(page_heading(&state), "Focus");
    }

    #[test]
    fn responsive_column_counts_respect_clamps() {
        let mut state = UiState::default();

        // Default 1380 - 248 - 344 = 788 => 4 grid cols, 2 quick cols, 3 mood cols
        assert_eq!(grid_columns(&state), 4);
        assert_eq!(quick_picks_columns(&state), 2);
        assert_eq!(mood_columns(&state), 3);

        // Panel closed: 1380 - 248 = 1132 => 6 grid cols, 3 quick cols, 5 mood cols
        state.config.appearance.panel_open = false;
        assert_eq!(grid_columns(&state), 6);
        assert_eq!(quick_picks_columns(&state), 3);
        assert_eq!(mood_columns(&state), 5);

        // Ultra-wide: clamped to 7 grid cols, 5 mood cols
        state.viewport_w = 2560.0;
        assert_eq!(grid_columns(&state), 7);
        assert_eq!(mood_columns(&state), 5);

        // Narrow window: clamped to 2 grid cols, 2 quick cols, 3 mood cols
        state.viewport_w = 720.0;
        state.config.appearance.panel_open = true;
        assert_eq!(grid_columns(&state), 2);
        assert_eq!(quick_picks_columns(&state), 2);
        assert_eq!(mood_columns(&state), 3);

        // Defensive NaN handling
        state.viewport_w = f32::NAN;
        assert!((2..=7).contains(&grid_columns(&state)));
    }

    #[test]
    fn home_browse_view_builds_across_states_routes_and_palettes() {
        let page = sample_full_page();

        for dark in [true, false] {
            let palette = Palette::build(Seed::DEFAULT, dark);

            // Offline state
            let mut offline = UiState {
                palette,
                ..UiState::default()
            };
            offline.config.downloads.offline_mode = true;
            let _ = home_browse_view(&offline);

            // Loading skeleton state
            let loading = UiState {
                palette,
                page_loading: true,
                ..UiState::default()
            };
            let _ = home_browse_view(&loading);

            // Error state
            let err_state = UiState {
                palette,
                page_error: Some("Network request timed out".to_owned()),
                ..UiState::default()
            };
            let _ = home_browse_view(&err_state);

            // Full loaded pages across all browse routes
            for route in [
                Route::Home,
                Route::Explore,
                Route::NewReleases,
                Route::Charts,
                Route::Moods,
                Route::History,
            ] {
                let mut loaded = UiState {
                    route,
                    palette,
                    current_page: Some(page.clone()),
                    ..UiState::default()
                };
                let _ = home_browse_view(&loaded);

                // Also verify unfiltered Home layout (Quick picks -> chips -> shelves)
                if let Some(pg) = loaded.current_page.as_mut() {
                    for chip in &mut pg.chips {
                        chip.selected = false;
                    }
                }
                let _ = home_browse_view(&loaded);

                loaded.collection.loading_more = true;
                let _ = home_browse_view(&loaded);
            }

            // Direct render_sections reuse (Artist / Search / Library mode)
            let reuse_state = UiState {
                palette,
                ..UiState::default()
            };
            let _ = render_sections(&reuse_state, &page.sections, false);
        }
    }
}

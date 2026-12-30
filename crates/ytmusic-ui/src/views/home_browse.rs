//! Unified Home, Explore, New Releases, Charts, Moods and Genres, and History
//! browsing view plus the shared section renderer reused by Artist, Library,
//! and Search views.

use std::borrow::Cow;
use std::collections::HashSet;

use chrono::{Local, Timelike};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, hover, image, mouse_area, row, scrollable, space,
    stack, text,
};
use iced::{
    Background, Border, Color, ContentFit, Element, Gradient, Length, Padding, Radians, Shadow,
    Theme, Vector, border, gradient,
};
use ytmusic_core::{
    BrowseTarget, Item, ItemKind, LikeStatus, Page, Route, Section, SectionLayout, WatchEndpoint,
    best_thumbnail, normalize_playlist_id,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette, oklch_to_color};
use crate::widgets::cards::{CardActions, card, card_grid, card_shelf, feature_card};
use crate::widgets::controls::play_disc_button;
use crate::widgets::media::{chips_bar, empty_state, skeleton_cards, skeleton_rows};
use crate::widgets::track_table::{
    SortDir, TrackRowCallbacks, TrackRowState, TrackSort, TrackTableConfig, track_table,
};

const PAGE_PAD_X: f32 = 32.0;
const PAGE_PAD_TOP: f32 = 28.0;
const PAGE_PAD_BOTTOM: f32 = 132.0;

const DEFAULT_VIEWPORT_WIDTH: f32 = 1380.0;
const DEFAULT_SIDEBAR_WIDTH: f32 = 248.0;
const SLIM_SIDEBAR_WIDTH: f32 = 72.0;
const DEFAULT_PANEL_WIDTH: f32 = 344.0;

const SECTION_GAP: f32 = 46.0;
const JUMP_BACK_HEIGHT: f32 = 72.0;
const JUMP_BACK_RADIUS: f32 = 12.0;
const JUMP_BACK_PLAY_DIAMETER: f32 = 42.0;
const MAX_JUMP_BACK_ITEMS: usize = 8;

const HOME_TILE_HEIGHT: f32 = 66.0;
const HOME_TILE_RADIUS: f32 = 12.0;
const HOME_TILE_PLAY_DIAMETER: f32 = 38.0;
const HOME_TILE_ROWS: usize = 3;

const CARD_WIDTH: f32 = 168.0;
const FEATURE_GAP: f32 = 18.0;
const GRID_SPACING: f32 = 12.0;
const GRID_COL_STRIDE: f32 = 188.0;
const TILE_SPACING: f32 = 12.0;

/// Always-dark surface base (`#1b1718`) matching `Feature.vue`.
const FEATURE_BASE: Color = Color::from_rgba(27.0 / 255.0, 23.0 / 255.0, 24.0 / 255.0, 1.0);

/// Unified browse view for `Home`, `Explore`, `NewReleases`, `Charts`, `Moods`,
/// and `History`.
///
/// Mirrors Electron's `BrowseView.vue`, `JumpBack.vue`, `Sections.vue`, and
/// `PageFrame.vue` with responsive padding (`clamp(18px, 3cqw, 36px)` horizontal,
/// `28px` top, `132px` bottom clearance above `PlayerDock`), tight greeting ->
/// 2/4-column `JumpBack` grid, horizontal `Chips` strip, Home `Tile` rails &
/// `Feature` lead cards, and spacious `46px` section rhythm.
pub fn home_browse_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let p = state.palette;
    let pad_x = page_pad_x(state);
    let is_home_root = matches!(state.route, Route::Home);
    let is_filtered_home =
        matches!(&state.route, Route::Browse { target } if target.id == "FEmusic_home");
    let show_page_h1 = !(is_filtered_home
        && state
            .current_page
            .as_ref()
            .and_then(|pg| pg.header.as_ref())
            .is_none());
    let heading = page_heading(state);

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

        let header = build_page_header(state, heading, p);
        return Column::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .push(padded_header(header, pad_x))
            .push(offline_body)
            .into();
    }

    // 2. Signed-out History gate (BrowseView.vue hides chips and shows Sign in invite).
    if matches!(state.route, Route::History) && !state.account.signed_in {
        let sign_in_btn = button(
            row![
                icons::log_in(15.0, p.well),
                text("Sign in")
                    .size(14.0)
                    .font(theme::FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(38.0))
        .padding(Padding::from([0.0_f32, 20.0_f32]))
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::OpenSignInModal);

        let invite = Column::new()
            .spacing(16.0)
            .width(Length::Fill)
            .push(
                text("Sign in to see the songs and videos you have listened to.")
                    .size(14.5)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto),
            )
            .push(sign_in_btn);

        let content = Column::new()
            .width(Length::Fill)
            .spacing(24.0)
            .push(build_page_header(state, heading, p))
            .push(invite);

        return wrap_page_scrollable(content.into(), pad_x, p);
    }

    let error_msg = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // 3. Empty state when there is nothing to display (no error, not loading).
    if !state.page_loading && error_msg.is_none() {
        match state.current_page.as_ref() {
            Some(page) if page.sections.is_empty() => {
                let mut full_col = Column::new().width(Length::Fill).height(Length::Fill);

                if show_page_h1 {
                    full_col =
                        full_col.push(padded_header(build_page_header(state, heading, p), pad_x));
                }

                if !page.chips.is_empty() {
                    full_col = full_col.push(
                        container(chips_bar(&page.chips, p, |_, chip| {
                            UiMessage::SelectChip(chip.browse.clone())
                        }))
                        .width(Length::Fill)
                        .padding(Padding {
                            top: 24.0,
                            right: pad_x,
                            bottom: 0.0,
                            left: pad_x,
                        }),
                    );
                }

                full_col = full_col.push(build_empty_browse_state(state, p));
                return full_col.into();
            }
            None => {
                let mut full_col = Column::new().width(Length::Fill).height(Length::Fill);
                if show_page_h1 {
                    full_col =
                        full_col.push(padded_header(build_page_header(state, heading, p), pad_x));
                }
                return full_col.push(build_empty_browse_state(state, p)).into();
            }
            Some(_) => {}
        }
    }

    // 4. Scrollable page body matching BrowseView.vue + JumpBack.vue + Sections.vue.
    let mut content = Column::new().width(Length::Fill).spacing(0.0);

    // 4a. JumpBack (unfiltered Home with >= 4 personal collections) OR standard editorial H1.
    let jump_back_entries = if is_home_root {
        collect_jump_back_entries(state)
    } else {
        Vec::new()
    };

    if is_home_root && jump_back_entries.len() > 3 {
        let jump_back_block = Column::new()
            .width(Length::Fill)
            .spacing(22.0)
            .push(build_page_header(state, heading, p))
            .push(render_jump_back_grid(state, jump_back_entries, p));

        content = content.push(
            container(jump_back_block)
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: SECTION_GAP,
                    left: 0.0,
                }),
        );
    } else if show_page_h1 {
        content = content.push(
            container(build_page_header(state, heading, p))
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 24.0,
                    left: 0.0,
                }),
        );
    }

    if state.config.downloads.offline_mode {
        content = content.push(
            container(build_offline_cached_banner(p))
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 20.0,
                    left: 0.0,
                }),
        );
    }

    if let Some(err) = error_msg {
        content = content.push(
            container(build_error_banner(err, p))
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 20.0,
                    left: 0.0,
                }),
        );
    }

    match state.current_page.as_ref() {
        Some(page) => {
            // Chips strip right above Sections (BrowseView.vue: `.chips { margin-bottom: 32px; }`).
            if !page.chips.is_empty() {
                content = content.push(
                    container(chips_bar(&page.chips, p, |_, chip| {
                        UiMessage::SelectChip(chip.browse.clone())
                    }))
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 32.0,
                        left: 0.0,
                    }),
                );
            }

            if page.sections.is_empty() && state.page_loading {
                content = content.push(build_loading_skeleton(p));
            } else if matches!(state.route, Route::History) {
                content = content.push(render_history_sections(state, &page.sections, p));
            } else if !page.sections.is_empty() {
                // Home & filtered-Home render Sections in `home` mode (Tiles + Feature lead cards).
                let home_mode = is_home_root || is_filtered_home;
                content = content.push(render_sections_inner(state, &page.sections, home_mode));
            }

            if page.continuation.is_some() {
                content = content.push(
                    container(build_load_more_button(state.collection.loading_more, p))
                        .width(Length::Fill)
                        .padding(Padding {
                            top: 28.0,
                            right: 0.0,
                            bottom: 0.0,
                            left: 0.0,
                        }),
                );
            }
        }
        None => {
            if state.page_loading {
                content = content.push(build_loading_skeleton(p));
            }
        }
    }

    wrap_page_scrollable(content.into(), pad_x, p)
}

/// Renders an ordered list of catalog [`Section`] values using the appropriate
/// layout for each [`SectionLayout`] variant.
///
/// Designed for reuse across Home/Explore/Charts/Moods/History as well as
/// Artist, Library, and Search views. When `compact_first_tracks` is `true`
/// (`home` mode, matching `Sections.vue`), track sections render as 3-row
/// horizontal `Tile` rails and the first qualifying playlist/album card shelf
/// renders as dark editorial `Feature` lead cards; otherwise (`browse` mode)
/// track sections render using [`track_table`] and card shelves render as
/// responsive horizontal carousels.
pub fn render_sections<'a>(
    state: &'a UiState,
    sections: &'a [Section],
    compact_first_tracks: bool,
) -> Element<'a, UiMessage> {
    render_sections_inner(state, sections, compact_first_tracks)
}

fn render_sections_inner<'a>(
    state: &'a UiState,
    sections: &'a [Section],
    home_mode: bool,
) -> Element<'a, UiMessage> {
    let p = state.palette;
    let mut blocks: Vec<Element<'a, UiMessage>> = Vec::with_capacity(sections.len());

    // Sections.vue: on Home, promote the first card shelf (> 3 items, all playlists/albums)
    // into a horizontal Feature lead-card shelf.
    let lead_idx = if home_mode {
        sections.iter().position(|section| {
            section.layout == SectionLayout::Cards
                && section.items.len() > 3
                && section
                    .items
                    .iter()
                    .all(|item| matches!(item.kind, ItemKind::Playlist | ItemKind::Album))
        })
    } else {
        None
    };

    for (section_idx, section) in sections.iter().enumerate() {
        let block = match section.layout {
            SectionLayout::Message => render_message_section(section, p),
            SectionLayout::Feature => render_feature_section(state, section, p),
            SectionLayout::Tracks => {
                if section.items.is_empty() {
                    None
                } else if home_mode {
                    Some(render_home_tiles_shelf(state, section, p))
                } else {
                    Some(render_tracks_section(state, section, p))
                }
            }
            SectionLayout::Cards => {
                if section.items.is_empty() {
                    None
                } else if lead_idx == Some(section_idx) {
                    Some(render_lead_feature_shelf(state, section, p))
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
        .spacing(SECTION_GAP)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// JumpBack Grid (JumpBack.vue: 2-col < 1100px / 4-col >= 1100px, 72px tiles)
// ---------------------------------------------------------------------------

struct JumpBackEntry {
    title: String,
    thumb: Option<String>,
    browse: BrowseTarget,
    playlist_id: Option<String>,
    item: Item,
}

fn collect_jump_back_entries(state: &UiState) -> Vec<JumpBackEntry> {
    let mut entries: Vec<JumpBackEntry> = Vec::with_capacity(MAX_JUMP_BACK_ITEMS);
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_titles: HashSet<String> = HashSet::new();

    let mut push_unique = |entry: JumpBackEntry| {
        if entries.len() >= MAX_JUMP_BACK_ITEMS {
            return;
        }
        let norm_browse = normalize_playlist_id(&entry.browse.id).to_ascii_lowercase();
        let norm_pl = entry
            .playlist_id
            .as_deref()
            .map(|id| normalize_playlist_id(id).to_ascii_lowercase());
        let title_key = entry.title.trim().to_ascii_lowercase();

        if title_key.is_empty()
            || seen_titles.contains(&title_key)
            || (!norm_browse.is_empty() && seen_ids.contains(&norm_browse))
            || norm_pl.as_deref().is_some_and(|id| seen_ids.contains(id))
        {
            return;
        }

        if !norm_browse.is_empty() {
            seen_ids.insert(norm_browse);
        }
        if let Some(pl) = norm_pl {
            seen_ids.insert(pl);
        }
        seen_titles.insert(title_key);
        entries.push(entry);
    };

    // 1. Pinned collections (playlists, albums, podcasts) first.
    for pin in &state.pins {
        if !pin.kind.is_collection() {
            continue;
        }
        let item = Item {
            key: format!("jb:pin:{}", pin.id),
            kind: pin.kind,
            title: pin.title.clone(),
            artists: Vec::new(),
            album: None,
            details: Vec::new(),
            thumbs: pin
                .thumb
                .as_ref()
                .map(|url| {
                    vec![ytmusic_core::Thumbnail {
                        url: url.clone(),
                        width: 226,
                        height: 226,
                    }]
                })
                .unwrap_or_default(),
            duration: None,
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: None,
            playlist_id: pin.playlist_id.clone(),
            set_video_id: None,
            play: pin.playlist_id.as_ref().map(|pid| WatchEndpoint {
                video_id: None,
                playlist_id: Some(normalize_playlist_id(pid).to_owned()),
                params: None,
                index: None,
            }),
            shuffle: None,
            radio: None,
            browse: Some(pin.browse.clone()),
            like_status: None,
            in_library: Some(true),
            library_tokens: None,
        };
        push_unique(JumpBackEntry {
            title: pin.title.clone(),
            thumb: pin.thumb.clone(),
            browse: pin.browse.clone(),
            playlist_id: pin.playlist_id.clone(),
            item,
        });
    }

    // 2. Downloaded collections (most recently updated first).
    let mut downloaded: Vec<&ytmusic_core::DownloadedCollection> =
        state.downloads.collections.values().collect();
    downloaded.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
    for col in downloaded {
        let browse = BrowseTarget {
            id: col.id.clone(),
            params: None,
            kind: Some(col.kind),
        };
        let item = Item {
            key: format!("jb:dl:{}", col.id),
            kind: col.kind,
            title: col.title.clone(),
            artists: Vec::new(),
            album: None,
            details: Vec::new(),
            thumbs: col
                .cover
                .as_ref()
                .map(|url| {
                    vec![ytmusic_core::Thumbnail {
                        url: url.clone(),
                        width: 226,
                        height: 226,
                    }]
                })
                .unwrap_or_default(),
            duration: None,
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: None,
            playlist_id: col.playlist_id.clone(),
            set_video_id: None,
            play: col.playlist_id.as_ref().map(|pid| WatchEndpoint {
                video_id: None,
                playlist_id: Some(normalize_playlist_id(pid).to_owned()),
                params: None,
                index: None,
            }),
            shuffle: None,
            radio: None,
            browse: Some(browse.clone()),
            like_status: None,
            in_library: Some(true),
            library_tokens: None,
        };
        push_unique(JumpBackEntry {
            title: col.title.clone(),
            thumb: col.cover.clone(),
            browse,
            playlist_id: col.playlist_id.clone(),
            item,
        });
    }

    // 3. Top listened albums from listening history.
    for ranked in &state.listening.summary.top_albums {
        let Some(browse) = ranked.browse.clone() else {
            continue;
        };
        let item = Item {
            key: format!("jb:alb:{}", ranked.key),
            kind: ItemKind::Album,
            title: ranked.title.clone(),
            artists: ranked.artists.clone(),
            album: None,
            details: Vec::new(),
            thumbs: ranked
                .thumb
                .as_ref()
                .map(|url| {
                    vec![ytmusic_core::Thumbnail {
                        url: url.clone(),
                        width: 226,
                        height: 226,
                    }]
                })
                .unwrap_or_default(),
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
            browse: Some(browse.clone()),
            like_status: None,
            in_library: Some(true),
            library_tokens: None,
        };
        push_unique(JumpBackEntry {
            title: ranked.title.clone(),
            thumb: ranked.thumb.clone(),
            browse,
            playlist_id: None,
            item,
        });
    }

    entries
}

fn jump_back_columns(state: &UiState) -> usize {
    if main_pane_width(state) >= 1100.0 {
        4
    } else {
        2
    }
}

fn render_jump_back_grid<'a>(
    state: &'a UiState,
    entries: Vec<JumpBackEntry>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let cols = jump_back_columns(state);
    let show_play_disc = main_pane_width(state) > 620.0;

    let tiles: Vec<Element<'a, UiMessage>> = entries
        .into_iter()
        .map(|entry| build_jump_back_tile(state, entry, show_play_disc, p))
        .collect();

    card_grid(tiles, cols, TILE_SPACING)
}

fn build_jump_back_tile<'a>(
    state: &'a UiState,
    entry: JumpBackEntry,
    show_play_disc: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let is_current = is_jump_back_current(state, &entry);
    let is_playing = is_current && state.is_playing();

    let cover_handle = entry
        .thumb
        .as_deref()
        .and_then(|url| state.images.get(url))
        .cloned();
    let art_radius = border::Radius {
        top_left: JUMP_BACK_RADIUS,
        top_right: 0.0,
        bottom_right: 0.0,
        bottom_left: JUMP_BACK_RADIUS,
    };
    let artwork = render_cover_handle(
        cover_handle,
        JUMP_BACK_HEIGHT,
        JUMP_BACK_HEIGHT,
        art_radius,
        false,
        p,
    );

    let title_color = if is_current { p.accent } else { p.ink };
    let title_box = container(
        text(entry.title)
            .size(15.0)
            .font(theme::FONT_SEMIBOLD)
            .line_height(1.25_f32)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .max_height(38.0)
    .align_y(Vertical::Center)
    .clip(true);

    let right_pad = if show_play_disc && is_current {
        JUMP_BACK_PLAY_DIAMETER + 22.0
    } else {
        14.0
    };

    let row_body = row![artwork, title_box]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(JUMP_BACK_HEIGHT));

    let tile_btn = button(row_body)
        .width(Length::Fill)
        .height(Length::Fixed(JUMP_BACK_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: right_pad,
            bottom: 0.0,
            left: 0.0,
        })
        .clip(true)
        .style(jump_back_tile_style(p))
        .on_press(UiMessage::OpenBrowse(entry.browse.clone()));

    let play_msg = if is_current {
        Some(UiMessage::TogglePlayPause)
    } else {
        play_action_for_item(&entry.item, &[], None, false)
    };
    let menu_msg = menu_message(&entry.item);

    let interactive: Element<'a, UiMessage> = if show_play_disc {
        if let Some(play_action) = play_msg {
            let disc_layer = container(play_disc_button(
                is_playing,
                JUMP_BACK_PLAY_DIAMETER,
                p,
                Some(play_action),
            ))
            .width(Length::Fill)
            .height(Length::Fixed(JUMP_BACK_HEIGHT))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .padding(Padding {
                top: 0.0,
                right: 12.0,
                bottom: 0.0,
                left: 0.0,
            });

            if is_current {
                stack![tile_btn, disc_layer]
                    .width(Length::Fill)
                    .height(Length::Fixed(JUMP_BACK_HEIGHT))
                    .into()
            } else {
                hover(tile_btn, disc_layer)
            }
        } else {
            tile_btn.into()
        }
    } else {
        tile_btn.into()
    };

    mouse_area(interactive).on_right_press(menu_msg).into()
}

fn is_jump_back_current(state: &UiState, entry: &JumpBackEntry) -> bool {
    let active_pl = state
        .player
        .playlist_id
        .as_deref()
        .or_else(|| {
            state
                .player
                .track
                .as_ref()
                .and_then(|t| t.playlist_id.as_deref())
        })
        .map(normalize_playlist_id)
        .filter(|id| !id.is_empty());

    let Some(active_pl) = active_pl else {
        return false;
    };

    if entry
        .playlist_id
        .as_deref()
        .map(normalize_playlist_id)
        .is_some_and(|pid| pid == active_pl)
    {
        return true;
    }

    let norm_browse = normalize_playlist_id(&entry.browse.id);
    !norm_browse.is_empty() && norm_browse == active_pl
}

fn jump_back_tile_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: JUMP_BACK_RADIUS.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.18))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.24))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.05))),
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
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

fn padded_header<'a>(header: Element<'a, UiMessage>, pad_x: f32) -> Element<'a, UiMessage> {
    container(header)
        .width(Length::Fill)
        .padding(Padding {
            top: PAGE_PAD_TOP,
            right: pad_x,
            bottom: 0.0,
            left: pad_x,
        })
        .into()
}

fn wrap_page_scrollable<'a>(
    content: Element<'a, UiMessage>,
    pad_x: f32,
    p: Palette,
) -> Element<'a, UiMessage> {
    scrollable(container(content).width(Length::Fill).padding(Padding {
        top: PAGE_PAD_TOP,
        right: pad_x,
        bottom: PAGE_PAD_BOTTOM,
        left: pad_x,
    }))
    .width(Length::Fill)
    .height(Length::Fill)
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .margin(2.0)
            .scroller_width(6.0),
    ))
    .style(theme::subtle_scrollable_style(p))
    .into()
}

fn build_loading_skeleton<'a>(p: Palette) -> Element<'a, UiMessage> {
    Column::new()
        .width(Length::Fill)
        .spacing(32.0)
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
// Shared Shelf Header & Calm Strapline Formatting (Sections.vue + Shelf.vue)
// ---------------------------------------------------------------------------

fn is_lead_strap(strap: &str) -> bool {
    let trimmed = strap.trim();
    let Some(last) = trimmed.split_whitespace().last() else {
        return false;
    };
    last.eq_ignore_ascii_case("from")
        || last.eq_ignore_ascii_case("to")
        || last.eq_ignore_ascii_case("with")
}

fn calm_uppercase(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let has_alpha = trimmed.chars().any(char::is_alphabetic);
    if has_alpha && trimmed == trimmed.to_uppercase() {
        let mut chars = trimmed.chars();
        if let Some(first) = chars.next() {
            let mut out = String::with_capacity(trimmed.len());
            out.push(first);
            out.push_str(&chars.as_str().to_lowercase());
            return out;
        }
    }
    trimmed.to_owned()
}

/// Applies `Sections.vue`'s calm strapline rules:
/// `"MORE FROM"` + `"Daft Punk"` -> title `"More from Daft Punk"`, strap `None`.
/// `"START RADIO FROM A SONG"` + `"Quick picks"` -> title `"Quick picks"`, strap `"Start radio from a song"`.
pub(crate) fn calm_section_title_and_strap(section: &Section) -> (Option<String>, Option<String>) {
    let title = section
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let strap = section
        .strapline
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match (strap, title) {
        (Some(s), Some(t)) if is_lead_strap(s) => {
            (Some(format!("{} {t}", calm_uppercase(s))), None)
        }
        (Some(s), Some(t)) => (Some(t.to_owned()), Some(calm_uppercase(s))),
        (Some(s), None) => (Some(calm_uppercase(s)), None),
        (None, Some(t)) => (Some(t.to_owned()), None),
        (None, None) => (None, None),
    }
}

/// Renders an Electron `Shelf.vue` header (`25px` Bold `line_height: 1.15`,
/// optional calm `14px` `ink2` strapline underneath, and quiet `"Show all"` button).
pub(crate) fn shelf_header<'a>(
    title: impl Into<String>,
    strap: Option<String>,
    more_label: Option<&'a str>,
    on_more: Option<UiMessage>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let title_str: String = title.into();
    let mut heading_col = Column::new().spacing(3.0).width(Length::Fill);

    if !title_str.is_empty() {
        let title_text = text(title_str)
            .size(25.0)
            .font(theme::FONT_BOLD)
            .line_height(1.15_f32)
            .color(p.ink)
            .shaping(text::Shaping::Auto);

        if let Some(ref more_msg) = on_more {
            let title_btn = button(title_text)
                .padding(Padding::ZERO)
                .style(shelf_title_link_style(p))
                .on_press(more_msg.clone());
            heading_col = heading_col.push(title_btn);
        } else {
            heading_col = heading_col.push(title_text);
        }
    }

    if let Some(sub) = strap.filter(|s| !s.trim().is_empty()) {
        heading_col = heading_col.push(
            text(sub)
                .size(14.0)
                .line_height(1.3_f32)
                .color(p.ink2)
                .shaping(text::Shaping::Auto),
        );
    }

    let mut header_row = Row::new()
        .spacing(8.0)
        .width(Length::Fill)
        .align_y(Vertical::Bottom)
        .push(heading_col);

    if let Some(msg) = on_more {
        let label = more_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Show all");

        let more_btn = button(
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
        .height(Length::Fixed(36.0))
        .padding(Padding::from([0.0_f32, 16.0_f32]))
        .style(quiet_pill_button_style(p))
        .on_press(msg);

        header_row = header_row.push(more_btn);
    }

    container(header_row)
        .width(Length::Fill)
        .align_y(Vertical::Bottom)
        .into()
}

fn shelf_title_link_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => p.ink.scale_alpha(0.84),
            _ => p.ink,
        },
        border: Border::default(),
        ..button::Style::default()
    }
}

pub(crate) fn quiet_pill_button_style(
    p: Palette,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 18.0.into(),
        };
        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Per-Layout Section Renderers (Sections.vue + Feature.vue + Tile.vue)
// ---------------------------------------------------------------------------

fn wrap_with_section_header<'a>(
    section: &'a Section,
    body: Element<'a, UiMessage>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let (title, strap) = calm_section_title_and_strap(section);
    let on_more = section
        .more
        .as_ref()
        .map(|target| UiMessage::OpenBrowse(target.clone()));

    if title.is_none() && strap.is_none() && on_more.is_none() {
        return body;
    }

    let header = shelf_header(title.unwrap_or_default(), strap, None, on_more, p);

    Column::new()
        .spacing(12.0)
        .width(Length::Fill)
        .push(header)
        .push(body)
        .into()
}

/// History view day-grouped sections (`BrowseView.vue` `.day`).
fn render_history_sections<'a>(
    state: &'a UiState,
    sections: &'a [Section],
    p: Palette,
) -> Element<'a, UiMessage> {
    if sections.is_empty() {
        return text("No listening history yet.")
            .size(14.5)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .into();
    }

    let mut day_blocks: Vec<Element<'a, UiMessage>> = Vec::with_capacity(sections.len());

    for section in sections {
        let mut day_col = Column::new().spacing(10.0).width(Length::Fill);

        if let Some(title) = section
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            day_col = day_col.push(
                text(title)
                    .size(20.0)
                    .font(theme::FONT_BOLD)
                    .line_height(1.2_f32)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto),
            );
        }

        if !section.items.is_empty() {
            day_col = day_col.push(render_track_table(state, &section.items, false));
        } else if let Some(msg) = section
            .text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            day_col = day_col.push(
                text(msg)
                    .size(14.0)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto),
            );
        }

        day_blocks.push(day_col.into());
    }

    Column::with_children(day_blocks)
        .spacing(36.0)
        .width(Length::Fill)
        .into()
}

/// Home `Tracks` shelf (`Sections.vue` `.columns.tiles` + `Tile.vue`):
/// 3 stacked `66px`-tall tiles per column in a responsive horizontal shelf rail.
fn render_home_tiles_shelf<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let inner_w = inner_pane_width(state);
    let visible_cols = home_tiles_visible_columns(state);
    let col_w = ((inner_w - TILE_SPACING * (visible_cols.saturating_sub(1) as f32))
        / visible_cols as f32)
        .floor()
        .max(240.0);

    let context_items = playable_context(&section.items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let num_cols = section.items.len().div_ceil(HOME_TILE_ROWS);
    let body: Element<'a, UiMessage> = if num_cols <= visible_cols {
        // Fits cleanly without horizontal overflow — fill exact width with zero scrollbar.
        let mut row_cells: Vec<Element<'a, UiMessage>> = Vec::with_capacity(visible_cols);
        for chunk in section.items.chunks(HOME_TILE_ROWS) {
            let mut col = Column::with_capacity(chunk.len())
                .spacing(TILE_SPACING)
                .width(Length::Fill);

            for item in chunk {
                let is_current = is_item_current(state, item);
                let is_playing = is_current && state.is_playing();
                let on_play = if is_current {
                    UiMessage::TogglePlayPause
                } else {
                    play_message_for_track(item, context_items.clone(), fallback_pl)
                };
                col = col.push(build_home_tile(
                    state,
                    item,
                    is_current,
                    is_playing,
                    p,
                    on_play,
                    menu_message(item),
                ));
            }
            row_cells.push(col.into());
        }
        while row_cells.len() < visible_cols && row_cells.len() > 1 {
            row_cells.push(space().width(Length::Fill).into());
        }
        Row::with_children(row_cells)
            .spacing(TILE_SPACING)
            .width(Length::Fill)
            .into()
    } else {
        let mut columns: Vec<Element<'a, UiMessage>> = Vec::with_capacity(num_cols);
        for chunk in section.items.chunks(HOME_TILE_ROWS) {
            let mut col = Column::with_capacity(chunk.len())
                .spacing(TILE_SPACING)
                .width(Length::Fixed(col_w));

            for item in chunk {
                let is_current = is_item_current(state, item);
                let is_playing = is_current && state.is_playing();
                let on_play = if is_current {
                    UiMessage::TogglePlayPause
                } else {
                    play_message_for_track(item, context_items.clone(), fallback_pl)
                };
                col = col.push(build_home_tile(
                    state,
                    item,
                    is_current,
                    is_playing,
                    p,
                    on_play,
                    menu_message(item),
                ));
            }

            columns.push(col.into());
        }
        card_shelf(columns, TILE_SPACING)
    };

    wrap_with_section_header(section, body, p)
}

fn home_tiles_visible_columns(state: &UiState) -> usize {
    let w = main_pane_width(state);
    if w >= 1700.0 {
        4
    } else if w >= 1100.0 {
        3
    } else if w >= 600.0 {
        2
    } else {
        1
    }
}

/// Exact `Tile.vue` (`66px` tall, `12px` radius, `ink @ 0.08` -> `0.16` hover,
/// flush-left `66×66` square artwork, `15px` semibold title, `13px` `ink2` artist,
/// hover/playing `38px` accent play disc).
fn build_home_tile<'a>(
    state: &'a UiState,
    item: &'a Item,
    is_current: bool,
    is_playing: bool,
    p: Palette,
    on_play: UiMessage,
    on_menu: UiMessage,
) -> Element<'a, UiMessage> {
    let thumb_url = best_thumbnail(&item.thumbs, 132);
    let cover_handle = thumb_url.and_then(|u| state.images.get(u)).cloned();
    let art_radius = border::Radius {
        top_left: HOME_TILE_RADIUS,
        top_right: 0.0,
        bottom_right: 0.0,
        bottom_left: HOME_TILE_RADIUS,
    };
    let artwork = render_cover_handle(
        cover_handle,
        HOME_TILE_HEIGHT,
        HOME_TILE_HEIGHT,
        art_radius,
        item.kind == ItemKind::Artist,
        p,
    );

    let title_color = if item.unavailable {
        p.ink3
    } else if is_current {
        p.accent
    } else {
        p.ink
    };

    let title_row = container(
        text(item.title.as_str())
            .size(15.0)
            .font(theme::FONT_SEMIBOLD)
            .line_height(1.22_f32)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(21.0))
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle_str = item_artists_or_details(item);
    let subtitle_color = if item.unavailable {
        p.ink3.scale_alpha(0.75)
    } else {
        p.ink2
    };
    let subtitle_row = container(
        text(subtitle_str)
            .size(13.0)
            .line_height(1.22_f32)
            .color(subtitle_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(18.0))
    .align_y(Vertical::Center)
    .clip(true);

    let words = column![title_row, subtitle_row]
        .spacing(2.0)
        .width(Length::Fill);

    let right_pad = if is_current {
        HOME_TILE_PLAY_DIAMETER + 22.0
    } else {
        14.0
    };

    let tile_btn = button(
        row![artwork, words]
            .spacing(14.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .height(Length::Fixed(HOME_TILE_HEIGHT)),
    )
    .width(Length::Fill)
    .height(Length::Fixed(HOME_TILE_HEIGHT))
    .padding(Padding {
        top: 0.0,
        right: right_pad,
        bottom: 0.0,
        left: 0.0,
    })
    .clip(true)
    .style(home_tile_style(p, is_current))
    .on_press_maybe((!item.unavailable).then_some(on_play.clone()));

    let disc = play_disc_button(
        is_playing,
        HOME_TILE_PLAY_DIAMETER,
        p,
        (!item.unavailable).then_some(on_play),
    );
    let disc_overlay = container(disc)
        .width(Length::Fill)
        .height(Length::Fixed(HOME_TILE_HEIGHT))
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 0.0,
        });

    let interactive: Element<'a, UiMessage> = if is_current {
        stack![tile_btn, disc_overlay]
            .width(Length::Fill)
            .height(Length::Fixed(HOME_TILE_HEIGHT))
            .into()
    } else {
        hover(tile_btn, disc_overlay)
    };

    mouse_area(interactive).on_right_press(on_menu).into()
}

fn home_tile_style(
    p: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let rest_alpha = if is_current { 0.13 } else { 0.08 };
    let hover_alpha = if is_current { 0.18 } else { 0.16 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: HOME_TILE_RADIUS.into(),
        };
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(rest_alpha))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(hover_alpha))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.22))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.05))),
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

/// Home `lead` section (`Sections.vue` `.features` + `Feature.vue`):
/// horizontal shelf of vertical always-dark editorial poster cards.
fn render_lead_feature_shelf<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let fit = feature_shelf_fit(state);
    let inner_w = inner_pane_width(state);
    let card_w = ((inner_w - FEATURE_GAP * (fit as f32 - 1.0)) / fit as f32)
        .floor()
        .clamp(192.0, 320.0);

    let context_items = playable_context(&section.items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let cards: Vec<Element<'a, UiMessage>> = section
        .items
        .iter()
        .map(|item| {
            build_editorial_feature_card(state, item, card_w, &context_items, fallback_pl, p)
        })
        .collect();

    let shelf = card_shelf(cards, FEATURE_GAP);
    wrap_with_section_header(section, shelf, p)
}

fn feature_shelf_fit(state: &UiState) -> usize {
    let w = main_pane_width(state);
    if w >= 1700.0 {
        6
    } else if w >= 1400.0 {
        5
    } else if w >= 860.0 {
        4
    } else if w >= 600.0 {
        3
    } else {
        2
    }
}

/// Vertical editorial poster card matching `Feature.vue`:
/// `18px` corners, always-dark `#1b1718` surface with soft artwork wash,
/// full-width 1:1 cover fading smoothly into dark body, `18px` bold white title,
/// `13px` detail (`rgba(255,255,255,0.78)`), and bottom-right `42px` white play disc.
fn build_editorial_feature_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    card_w: f32,
    context_items: &[Item],
    fallback_pl: Option<&str>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let dark = Palette::forced_dark(p.seed);
    let is_current = is_item_current(state, item);
    let is_playing = is_current && state.is_playing();
    let on_open = open_message_for_item(item, context_items, fallback_pl, is_current);
    let on_play = play_action_for_item(item, context_items, fallback_pl, is_current);
    let on_menu = menu_message(item);

    let thumb_url = best_thumbnail(&item.thumbs, (card_w.ceil() as u32).max(400));
    let cover_handle = thumb_url.and_then(|u| state.images.get(u)).cloned();

    let art_top_radius = border::Radius {
        top_left: 18.0,
        top_right: 18.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };

    let artwork = render_cover_handle(cover_handle, card_w, card_w, art_top_radius, false, dark);

    // Smooth bottom fade matching `Feature.vue` `mask-image: linear-gradient(#000 82%, transparent)`.
    let fade_scrim = container(
        space()
            .width(Length::Fixed(card_w))
            .height(Length::Fixed(card_w)),
    )
    .width(Length::Fixed(card_w))
    .height(Length::Fixed(card_w))
    .style(|_theme: &Theme| {
        let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
            .add_stop(0.0, Color::TRANSPARENT)
            .add_stop(0.68, Color::TRANSPARENT)
            .add_stop(1.0, FEATURE_BASE);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(grad))),
            border: Border::default(),
            ..container::Style::default()
        }
    });

    let art_stack = stack![artwork, fade_scrim]
        .width(Length::Fixed(card_w))
        .height(Length::Fixed(card_w));

    let has_play = on_play.is_some();
    let title_color = if is_current {
        dark.accent
    } else {
        Color::WHITE
    };

    let title_row = container(
        text(item.title.as_str())
            .size(18.0)
            .font(theme::FONT_BOLD)
            .line_height(1.2_f32)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(23.0))
    .align_y(Vertical::Center)
    .clip(true);

    let detail_str = item_artists_or_details(item);
    let detail_row = container(
        text(detail_str)
            .size(13.0)
            .line_height(1.32_f32)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.78))
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .height(Length::Fixed(35.0))
    .padding(Padding {
        top: 0.0,
        right: if has_play { 50.0 } else { 0.0 },
        bottom: 0.0,
        left: 0.0,
    })
    .clip(true);

    let words = container(
        column![title_row, detail_row]
            .spacing(4.0)
            .width(Length::Fill),
    )
    .width(Length::Fixed(card_w))
    .padding(Padding {
        top: 8.0,
        right: 18.0,
        bottom: 18.0,
        left: 18.0,
    });

    let card_body = column![art_stack, words]
        .spacing(0.0)
        .width(Length::Fixed(card_w));

    let card_btn = button(card_body)
        .width(Length::Fixed(card_w))
        .padding(Padding::ZERO)
        .clip(true)
        .style(editorial_feature_card_style(dark))
        .on_press(on_open);

    let card_el: Element<'a, UiMessage> = if let Some(play_msg) = on_play {
        let play_btn = white_play_disc(is_playing, 42.0, (!item.unavailable).then_some(play_msg));
        let play_overlay = container(play_btn)
            .width(Length::Fixed(card_w))
            .height(Length::Fill)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(14.0);

        stack![card_btn, play_overlay]
            .width(Length::Fixed(card_w))
            .into()
    } else {
        card_btn.into()
    };

    mouse_area(card_el).on_right_press(on_menu).into()
}

fn editorial_feature_card_style(dark: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let tint_chroma = if dark.seed.vivid {
        dark.seed.chroma.clamp(0.05, 0.10)
    } else {
        (dark.seed.chroma * 0.85).clamp(0.02, 0.045)
    };
    let hue = dark.seed.hue;
    let angle = Radians(std::f32::consts::PI);

    let active_grad = gradient::Linear::new(angle)
        .add_stop(0.0, FEATURE_BASE)
        .add_stop(0.72, oklch_to_color(0.185, tint_chroma, hue, 1.0))
        .add_stop(1.0, Color::from_rgb8(0x11, 0x0e, 0x0f));

    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.22, tint_chroma * 1.1, hue, 1.0))
        .add_stop(0.72, oklch_to_color(0.205, tint_chroma * 1.1, hue, 1.0))
        .add_stop(1.0, Color::from_rgb8(0x16, 0x12, 0x13));

    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.38),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 28.0,
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 18.0.into(),
        };
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(active_grad))),
                text_color: Color::WHITE,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Hovered | button::Status::Pressed => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(hover_grad))),
                text_color: Color::WHITE,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(FEATURE_BASE)),
                text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn white_play_disc<'a>(
    playing: bool,
    diameter: f32,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    let icon_size = (diameter * 0.45).round().clamp(14.0, 22.0);
    let icon_color = if on_press.is_some() {
        Color::BLACK
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.42)
    };
    let glyph: Element<'a, UiMessage> = if playing {
        icons::pause(icon_size, icon_color).into()
    } else {
        icons::play_optical(icon_size, icon_color)
    };

    button(container(glyph).center(Length::Fill))
        .width(Length::Fixed(diameter))
        .height(Length::Fixed(diameter))
        .padding(Padding::ZERO)
        .on_press_maybe(on_press)
        .style(|_theme, status| {
            let bg = match status {
                button::Status::Active => Color::WHITE,
                button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.90),
                button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.80),
                button::Status::Disabled => Color::from_rgba(1.0, 1.0, 1.0, 0.36),
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color::BLACK,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 999.0.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.30),
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 12.0,
                },
                ..button::Style::default()
            }
        })
        .into()
}

fn render_tracks_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let numbered = matches!(state.route, Route::Charts);
    let table = render_track_table(state, &section.items, numbered);
    wrap_with_section_header(section, table, p)
}

pub(crate) fn render_track_table<'a>(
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

/// Exact `Sections.vue` check: returns `true` when every item in the slice is a
/// landscape (`width > height * 1.5`) music video.
pub(crate) fn is_wide_video_items(items: &[Item]) -> bool {
    !items.is_empty()
        && items.iter().all(|item| {
            item.kind == ItemKind::Video
                && item
                    .thumbs
                    .last()
                    .is_some_and(|thumb| u64::from(thumb.width) * 2 > u64::from(thumb.height) * 3)
        })
}

pub(crate) fn is_wide_video_item_refs(items: &[&Item]) -> bool {
    !items.is_empty()
        && items.iter().all(|item| {
            item.kind == ItemKind::Video
                && item
                    .thumbs
                    .last()
                    .is_some_and(|thumb| u64::from(thumb.width) * 2 > u64::from(thumb.height) * 3)
        })
}

fn render_cards_shelf_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let wide = is_wide_video_items(&section.items);
    let shelf = render_cards_shelf_items(state, &section.items, wide, p);
    wrap_with_section_header(section, shelf, p)
}

pub(crate) fn render_cards_shelf_items<'a>(
    state: &'a UiState,
    items: &'a [Item],
    wide: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let refs: Vec<&'a Item> = items.iter().collect();
    render_cards_shelf_refs(state, &refs, wide, p)
}

pub(crate) fn render_cards_shelf_refs<'a>(
    state: &'a UiState,
    items: &[&'a Item],
    wide: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let width = shelf_card_width(state, wide);
    let context_items = playable_context_refs(items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let cards: Vec<Element<'a, UiMessage>> = items
        .iter()
        .map(|&item| {
            if wide {
                build_wide_video_card(state, item, width, &context_items, fallback_pl, p)
            } else {
                build_item_card(state, item, width, &context_items, fallback_pl, p)
            }
        })
        .collect();

    card_shelf(cards, if wide { 4.0 } else { 2.0 })
}

fn render_cards_grid_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    p: Palette,
) -> Element<'a, UiMessage> {
    let wide = is_wide_video_items(&section.items);
    let refs: Vec<&'a Item> = section.items.iter().collect();
    let grid = render_cards_grid_refs(state, &refs, wide, p);
    wrap_with_section_header(section, grid, p)
}

pub(crate) fn render_cards_grid_refs<'a>(
    state: &'a UiState,
    items: &[&'a Item],
    wide: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let cols = if wide {
        wide_grid_columns(state)
    } else {
        grid_columns(state)
    };
    let width = if wide {
        wide_grid_card_width(state, cols)
    } else {
        grid_card_width(state, cols)
    };
    let context_items = playable_context_refs(items);
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    let cards: Vec<Element<'a, UiMessage>> = items
        .iter()
        .map(|&item| {
            if wide {
                build_wide_video_card(state, item, width, &context_items, fallback_pl, p)
            } else {
                build_item_card(state, item, width, &context_items, fallback_pl, p)
            }
        })
        .collect();

    card_grid(cards, cols, GRID_SPACING)
}

/// Rich 92px OKLCH-gradient mood cards matching `Sections.vue` `.mood` / `.moods-shelf`.
fn render_moods_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    section_idx: usize,
    p: Palette,
) -> Element<'a, UiMessage> {
    let fallback_pl = page_header_playlist_id(state.current_page.as_ref());

    if section.more.is_some() {
        // 2-row horizontal scrollable shelf (`grid-template-rows: repeat(2, auto); grid-auto-columns: 210px; gap: 12px`).
        let mut columns: Vec<Element<'a, UiMessage>> =
            Vec::with_capacity(section.items.len().div_ceil(2));

        for (col_idx, pair) in section.items.chunks(2).enumerate() {
            let mut col = Column::with_capacity(pair.len())
                .spacing(TILE_SPACING)
                .width(Length::Fixed(210.0));
            for (row_idx, item) in pair.iter().enumerate() {
                let color_idx = section_idx.saturating_mul(7) + col_idx * 2 + row_idx;
                let on_open = open_message_for_item(item, &[], fallback_pl, false);
                col = col.push(build_gradient_mood_tile(item, color_idx, on_open));
            }
            columns.push(col.into());
        }

        let shelf = card_shelf(columns, TILE_SPACING);
        return wrap_with_section_header(section, shelf, p);
    }

    let cols = mood_columns(state);
    let tiles: Vec<Element<'a, UiMessage>> = section
        .items
        .iter()
        .enumerate()
        .map(|(item_idx, item)| {
            let on_open = open_message_for_item(item, &[], fallback_pl, false);
            build_gradient_mood_tile(item, section_idx.saturating_mul(7) + item_idx, on_open)
        })
        .collect();

    let grid = card_grid(tiles, cols, TILE_SPACING);
    wrap_with_section_header(section, grid, p)
}

fn build_gradient_mood_tile<'a>(
    item: &'a Item,
    color_idx: usize,
    on_open: UiMessage,
) -> Element<'a, UiMessage> {
    let hue = (24.0 + (color_idx as f32) * 137.508).rem_euclid(360.0);

    let label = container(
        text(item.title.as_str())
            .size(17.0)
            .font(theme::FONT_BOLD)
            .line_height(1.12_f32)
            .color(Color::WHITE)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Horizontal::Left)
    .align_y(Vertical::Bottom)
    .padding(Padding::from([14.0_f32, 16.0_f32]))
    .clip(true);

    button(label)
        .width(Length::Fill)
        .height(Length::Fixed(92.0))
        .padding(Padding::ZERO)
        .clip(true)
        .style(gradient_mood_tile_style(hue))
        .on_press(on_open)
        .into()
}

fn gradient_mood_tile_style(hue: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    let angle = Radians(150.0_f32.to_radians());
    let rest_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.56, 0.16, hue, 1.0))
        .add_stop(1.0, oklch_to_color(0.32, 0.13, hue, 1.0));
    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.64, 0.17, hue, 1.0))
        .add_stop(1.0, oklch_to_color(0.38, 0.14, hue, 1.0));
    let press_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.50, 0.15, hue, 1.0))
        .add_stop(1.0, oklch_to_color(0.28, 0.12, hue, 1.0));

    move |_theme, status| {
        let border = Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            width: 1.0,
            radius: 14.0.into(),
        };
        let bg = match status {
            button::Status::Active => rest_grad,
            button::Status::Hovered => hover_grad,
            button::Status::Pressed => press_grad,
            button::Status::Disabled => press_grad,
        };
        button::Style {
            background: Some(Background::Gradient(Gradient::Linear(bg))),
            text_color: Color::WHITE,
            border,
            ..button::Style::default()
        }
    }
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
            render_cards_shelf_items(state, extras, is_wide_video_items(extras), p)
        };

        Column::new()
            .spacing(16.0)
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

    // Sections.vue `.about`: open borderless editorial text block when no link action is attached.
    if section.more.is_none() {
        let mut col = Column::new().spacing(12.0).width(Length::Fill);

        if let Some(heading) = title {
            col = col.push(
                text(heading)
                    .size(25.0)
                    .font(theme::FONT_BOLD)
                    .line_height(1.15_f32)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto),
            );
        }

        if let Some(msg) = body {
            col = col.push(
                container(
                    text(msg)
                        .size(15.0)
                        .line_height(1.6_f32)
                        .color(p.ink2)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::WordOrGlyph),
                )
                .width(Length::Fill)
                .max_width(700.0),
            );
        }

        if let Some(strap) = strapline {
            col = col.push(
                text(strap)
                    .size(14.0)
                    .line_height(1.4_f32)
                    .color(p.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        }

        return Some(col.into());
    }

    // Clickable notice / spell-correction banner.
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

    let banner_row = row![
        icons::info(17.0, p.ink2),
        copy,
        icons::chevron_right(16.0, p.accent),
    ]
    .spacing(12.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    let target = section.more.clone()?;
    Some(
        button(banner_row)
            .width(Length::Fill)
            .padding(Padding::from([14.0_f32, 16.0_f32]))
            .style(info_banner_button_style(p))
            .on_press(UiMessage::OpenBrowse(target))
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
// Card, Wide Video Card, Playback, Identity & Responsive Geometry Helpers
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

/// 16:9 landscape music video card matching `Card.vue` `:wide="true"`.
fn build_wide_video_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    width: f32,
    context_items: &[Item],
    fallback_playlist_id: Option<&str>,
    p: Palette,
) -> Element<'a, UiMessage> {
    const CARD_PAD: f32 = 12.0;

    let card_w = width.max(200.0);
    let art_w = (card_w - CARD_PAD * 2.0).max(160.0);
    let art_h = (art_w * 9.0 / 16.0).round();

    let is_current = is_item_current(state, item);
    let is_playing = is_current && state.is_playing();
    let on_open = open_message_for_item(item, context_items, fallback_playlist_id, is_current);
    let on_play = play_action_for_item(item, context_items, fallback_playlist_id, is_current);
    let on_menu = menu_message(item);

    let thumb_url = best_thumbnail(&item.thumbs, (art_w.ceil() as u32).max(400));
    let cover_handle = thumb_url.and_then(|u| state.images.get(u)).cloned();
    let artwork = container(render_cover_handle(
        cover_handle,
        art_w,
        art_h,
        border::radius(10.0),
        false,
        p,
    ))
    .width(Length::Fixed(art_w))
    .height(Length::Fixed(art_h))
    .style(move |_theme: &Theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.36 } else { 0.16 }),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 22.0,
        },
        ..container::Style::default()
    });

    let title_color = if item.unavailable {
        p.ink3
    } else if is_current {
        p.accent
    } else {
        p.ink
    };

    let title_row = container(
        text(item.title.as_str())
            .size(15.0)
            .font(theme::FONT_SEMIBOLD)
            .line_height(1.3_f32)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_w))
    .height(Length::Fixed(21.0))
    .align_y(Vertical::Center)
    .clip(true);

    let detail_str = item_artists_or_details(item);
    let subtitle_row = container(
        text(detail_str)
            .size(13.0)
            .line_height(1.35_f32)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_w))
    .height(Length::Fixed(19.0))
    .align_y(Vertical::Center)
    .clip(true);

    let body = column![
        artwork,
        column![title_row, subtitle_row]
            .spacing(2.0)
            .width(Length::Fixed(art_w)),
    ]
    .spacing(12.0)
    .width(Length::Fixed(art_w));

    let card_btn = button(body)
        .width(Length::Fixed(card_w))
        .padding(CARD_PAD)
        .style(wide_card_surface_style(p))
        .on_press(on_open);

    let interactive: Element<'a, UiMessage> = if let Some(play_msg) = on_play {
        let play_layer = container(
            container(play_disc_button(
                is_playing,
                46.0,
                p,
                (!item.unavailable).then_some(play_msg),
            ))
            .width(Length::Fixed(art_w))
            .height(Length::Fixed(art_h))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(10.0),
        )
        .width(Length::Fixed(card_w))
        .height(Length::Fixed(CARD_PAD + art_h))
        .padding(Padding {
            top: CARD_PAD,
            right: CARD_PAD,
            bottom: 0.0,
            left: CARD_PAD,
        });

        if is_current {
            stack![card_btn, play_layer]
                .width(Length::Fixed(card_w))
                .into()
        } else {
            hover(card_btn, play_layer)
        }
    } else {
        card_btn.into()
    };

    mouse_area(interactive).on_right_press(on_menu).into()
}

fn wide_card_surface_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 16.0.into(),
        };
        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn render_cover_handle<'a>(
    handle: Option<image::Handle>,
    width: f32,
    height: f32,
    radius: border::Radius,
    round: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    if let Some(img_handle) = handle {
        let img = image(img_handle)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .content_fit(ContentFit::Cover)
            .border_radius(radius);

        container(img)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: None,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius,
                },
                ..container::Style::default()
            })
            .into()
    } else {
        let min_side = width.min(height);
        let icon_size = ((min_side * 0.30).clamp(16.0, 40.0) * 0.5).round() * 2.0;
        let glyph = if round {
            icons::user(icon_size, p.ink3)
        } else {
            icons::music(icon_size, p.ink3)
        };

        container(glyph)
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(height))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.08))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius,
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn item_artists_or_details(item: &Item) -> Cow<'_, str> {
    let artists: Vec<&str> = item
        .artists
        .iter()
        .map(|l| l.text.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !artists.is_empty() {
        return Cow::Owned(artists.join(", "));
    }

    let details: Vec<&str> = item
        .details
        .iter()
        .map(|l| l.text.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !details.is_empty() {
        return Cow::Owned(details.join(" · "));
    }

    if let Some(album) = item
        .album
        .as_ref()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
    {
        return Cow::Borrowed(album);
    }

    Cow::Borrowed("")
}

pub(crate) fn item_video_id(item: &Item) -> Option<&str> {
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

pub(crate) fn item_playlist_id(item: &Item) -> Option<&str> {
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

pub(crate) fn is_item_current(state: &UiState, item: &Item) -> bool {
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

fn playable_context_refs(items: &[&Item]) -> Vec<Item> {
    items
        .iter()
        .filter(|item| {
            !item.unavailable && (item.kind.is_playable_track() || item.video_id.is_some())
        })
        .map(|item| (*item).clone())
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

pub(crate) fn play_action_for_item(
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

pub(crate) fn open_message_for_item(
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

pub(crate) fn main_pane_width(state: &UiState) -> f32 {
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

/// Responsive horizontal page padding matching Electron's `--pad: clamp(18px, 3cqw, 36px)`.
pub(crate) fn page_pad_x(state: &UiState) -> f32 {
    (main_pane_width(state) * 0.03).clamp(18.0, 36.0).round()
}

fn inner_pane_width(state: &UiState) -> f32 {
    (main_pane_width(state) - page_pad_x(state) * 2.0).max(280.0)
}

fn shelf_card_width(state: &UiState, wide: bool) -> f32 {
    let pane_w = main_pane_width(state);
    let inner_w = inner_pane_width(state);
    if wide {
        let fit = if pane_w >= 1700.0 {
            6.0
        } else if pane_w >= 1400.0 {
            5.0
        } else if pane_w >= 1100.0 {
            4.0
        } else if pane_w >= 860.0 {
            3.0
        } else if pane_w >= 600.0 {
            2.0
        } else {
            1.5
        };
        (inner_w / fit).floor().clamp(240.0, 340.0)
    } else {
        let fit = if pane_w >= 1700.0 {
            9.0
        } else if pane_w >= 1400.0 {
            7.0
        } else if pane_w >= 1100.0 {
            6.0
        } else if pane_w >= 860.0 {
            5.0
        } else if pane_w >= 600.0 {
            4.0
        } else {
            3.0
        };
        (inner_w / fit).floor().clamp(CARD_WIDTH, 224.0)
    }
}

fn grid_columns(state: &UiState) -> usize {
    ((main_pane_width(state) / GRID_COL_STRIDE).floor() as usize).clamp(2, 7)
}

fn wide_grid_columns(state: &UiState) -> usize {
    ((main_pane_width(state) / 280.0).floor() as usize).clamp(1, 5)
}

fn grid_card_width(state: &UiState, cols: usize) -> f32 {
    let inner_w = (main_pane_width(state) - PAGE_PAD_X * 2.0).max(280.0);
    let gaps = GRID_SPACING * (cols.saturating_sub(1) as f32);
    let max_fit = ((inner_w - gaps) / (cols.max(1) as f32)).floor();
    max_fit.clamp(132.0, 224.0)
}

fn wide_grid_card_width(state: &UiState, cols: usize) -> f32 {
    let inner_w = inner_pane_width(state);
    let gaps = GRID_SPACING * (cols.saturating_sub(1) as f32);
    let max_fit = ((inner_w - gaps) / (cols.max(1) as f32)).floor();
    max_fit.clamp(220.0, 360.0)
}

#[allow(dead_code)]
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
    use ytmusic_core::{BrowseTarget, Chip, Header, ItemKind, Link, PinnedItem, Thumbnail};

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

        // Default 1380 - 248 - 344 = 788 => 4 grid cols, 2 quick cols, 3 mood cols, 2 jump-back cols
        assert_eq!(grid_columns(&state), 4);
        assert_eq!(quick_picks_columns(&state), 2);
        assert_eq!(mood_columns(&state), 3);
        assert_eq!(jump_back_columns(&state), 2);

        // Panel closed: 1380 - 248 = 1132 => 6 grid cols, 3 quick cols, 5 mood cols, 4 jump-back cols
        state.config.appearance.panel_open = false;
        assert_eq!(grid_columns(&state), 6);
        assert_eq!(quick_picks_columns(&state), 3);
        assert_eq!(mood_columns(&state), 5);
        assert_eq!(jump_back_columns(&state), 4);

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
    fn calm_section_title_and_strap_matches_electron_rules() {
        let lead = Section {
            key: "s1".to_owned(),
            title: Some("Daft Punk".to_owned()),
            strapline: Some("MORE FROM".to_owned()),
            text: None,
            layout: SectionLayout::Cards,
            items: Vec::new(),
            more: None,
            continuation: None,
        };
        assert_eq!(
            calm_section_title_and_strap(&lead),
            (Some("More from Daft Punk".to_owned()), None)
        );

        let sub = Section {
            key: "s2".to_owned(),
            title: Some("Quick picks".to_owned()),
            strapline: Some("START RADIO FROM A SONG".to_owned()),
            text: None,
            layout: SectionLayout::Tracks,
            items: Vec::new(),
            more: None,
            continuation: None,
        };
        assert_eq!(
            calm_section_title_and_strap(&sub),
            (
                Some("Quick picks".to_owned()),
                Some("Start radio from a song".to_owned())
            )
        );
    }

    #[test]
    fn play_action_for_playlist_cards_uses_playlist_and_vl_browse_fallbacks() {
        let vl_playlist = Item {
            key: "pl:1".to_owned(),
            kind: ItemKind::Playlist,
            title: "Late Night Synth".to_owned(),
            artists: Vec::new(),
            album: None,
            details: Vec::new(),
            thumbs: vec![Thumbnail {
                url: "https://example.invalid/pl.jpg".to_owned(),
                width: 226,
                height: 226,
            }],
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
                id: "VLPL_synth".to_owned(),
                params: None,
                kind: Some(ItemKind::Playlist),
            }),
            like_status: None,
            in_library: None,
            library_tokens: None,
        };

        assert!(matches!(
            play_action_for_item(&vl_playlist, &[], None, false),
            Some(UiMessage::PlayWatchEndpoint(ep)) if ep.playlist_id.as_deref() == Some("PL_synth")
        ));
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

            // Full loaded pages across all browse routes + JumpBack populated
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
                loaded.account.signed_in = true;
                loaded.pins = (0..4)
                    .map(|idx| PinnedItem {
                        id: format!("VLPL_{idx}"),
                        kind: ItemKind::Playlist,
                        title: format!("Pinned Mix {idx}"),
                        subtitle: "Playlist".to_owned(),
                        thumb: None,
                        browse: BrowseTarget {
                            id: format!("VLPL_{idx}"),
                            params: None,
                            kind: Some(ItemKind::Playlist),
                        },
                        playlist_id: Some(format!("PL_{idx}")),
                    })
                    .collect();
                let _ = home_browse_view(&loaded);

                // Also verify unfiltered Home layout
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

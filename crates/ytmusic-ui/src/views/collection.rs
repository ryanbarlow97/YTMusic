//! Album, playlist, and podcast collection detail view for `ytmusic-ui`.
//!
//! Renders the collection hero header, live offline download progress, editable
//! playlist controls, local filter and track count bar, unified sortable track
//! table, continuation loader, and trailing related card shelves.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Space, button, column, container, row, scrollable, space, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Theme, border, font,
};
use ytmusic_core::{
    BrowseTarget, CollectionDownloadProgress, CollectionDownloadState, Header, Item, ItemKind,
    LikeStatus, Link, Page, PlaybackState, Route, Section, SectionLayout, best_thumbnail,
    collection_progress, duration_text, kind_of_browse, normalize_playlist_id, parse_duration_str,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::cards::{
    CardActions, CollectionHeaderActions, CollectionHeaderProps, card, card_shelf,
    collection_header, section_header,
};
use crate::widgets::media::{chips_bar, cover, empty_state, skeleton_rows};
use crate::widgets::track_table::{
    TrackRowCallbacks, TrackRowState, TrackTableConfig, sort_track_indices, track_row, track_table,
    track_table_header,
};

/// Stable widget ID for focusing the collection's local track filter input.
pub const COLLECTION_FILTER_INPUT_ID: &str = "ytmusic-collection-filter-input";

const CARD_SHELF_WIDTH: f32 = 176.0;
const CARD_SHELF_SPACING: f32 = 14.0;
const PAGE_PADDING: Padding = Padding {
    top: 20.0,
    right: 24.0,
    bottom: 36.0,
    left: 24.0,
};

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

/// Renders the Album, Playlist, or Podcast collection detail view for `browse_id`.
pub fn collection_view<'a>(state: &'a UiState, browse_id: &'a str) -> Element<'a, UiMessage> {
    let palette = state.palette;

    if state.page_loading && state.current_page.is_none() {
        return loading_view(palette);
    }

    if let Some(error) = state.page_error.as_deref()
        && state.current_page.is_none()
    {
        return full_error_view(error, palette);
    }

    let Some(page) = state.current_page.as_ref() else {
        let retry_btn = button(
            row![
                icons::refresh(14.0, palette.on_accent),
                text("Reload")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Vertical::Center),
        )
        .padding([9.0_f32, 18.0_f32])
        .style(theme::accent_button_style(palette))
        .on_press(UiMessage::RefreshPage)
        .into();

        return empty_state(
            icons::disc(28.0, palette.ink3),
            "Collection unavailable",
            "We couldn't find any details for this collection yet.",
            Some(retry_btn),
            palette,
        );
    };

    loaded_collection_view(state, page, browse_id)
}

// ---------------------------------------------------------------------------
// Loaded Collection View
// ---------------------------------------------------------------------------

fn loaded_collection_view<'a>(
    state: &'a UiState,
    page: &'a Page,
    browse_id: &'a str,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let header = page.header.as_ref();
    let kind = resolve_collection_kind(header, browse_id);

    let (track_sections, extra_sections) = partition_sections(&page.sections);

    let mut all_track_refs: Vec<&'a Item> = Vec::new();
    for section in &track_sections {
        all_track_refs.extend(section.items.iter());
    }

    if header.is_none() && all_track_refs.is_empty() && extra_sections.is_empty() {
        let retry_btn = button(
            row![
                icons::refresh(14.0, palette.on_accent),
                text("Retry")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Vertical::Center),
        )
        .padding([9.0_f32, 18.0_f32])
        .style(theme::accent_button_style(palette))
        .on_press(UiMessage::RefreshPage)
        .into();

        return empty_state(
            icons::disc(28.0, palette.ink3),
            "Nothing to show here",
            "This collection didn't return any tracks or related items.",
            Some(retry_btn),
            palette,
        );
    }

    let track_ids: Vec<String> = all_track_refs
        .iter()
        .filter(|item| !item.unavailable)
        .filter_map(|item| item_video_id(item).map(str::to_owned))
        .collect();

    let download_progress = collection_progress(&state.downloads, browse_id, &track_ids);

    let header_playlist_id = header
        .and_then(|h| {
            h.playlist_id
                .as_deref()
                .or_else(|| h.play.as_ref().and_then(|ep| ep.playlist_id.as_deref()))
        })
        .filter(|id| !id.is_empty());

    let is_current_collection =
        is_collection_current(state, browse_id, header_playlist_id, &all_track_refs);
    let header_is_playing = state.is_playing() && is_current_collection;

    let mut content = Column::new().spacing(20.0).width(Length::Fill);

    if let Some(error) = state.page_error.as_deref() {
        content = content.push(inline_retry_banner(error, palette));
    } else if state.page_loading {
        content = content.push(refreshing_strip(palette));
    }

    // 1. Collection Hero Header + optional creator / editable playlist utility strip
    content = content.push(build_header_block(
        state,
        header,
        kind,
        browse_id,
        &all_track_refs,
        &track_ids,
        download_progress,
        header_is_playing,
    ));

    // 2. Optional page filter chips (e.g. season / topic selectors)
    if !page.chips.is_empty() {
        content = content.push(chips_bar(&page.chips, palette, |_idx, chip| {
            UiMessage::SelectChip(chip.browse.clone())
        }));
    }

    // 3. Track Filter Bar + Unified Sortable Track Table + Load More Continuation
    let has_continuation = page.continuation.is_some()
        || track_sections
            .iter()
            .any(|section| section.continuation.is_some());

    if !all_track_refs.is_empty() {
        let context_items: Vec<Item> = all_track_refs.iter().map(|item| (*item).clone()).collect();
        let indices = if track_sections.len() == 1 {
            sort_track_indices(
                track_sections[0].items.as_slice(),
                state.collection.sort,
                state.collection.dir,
                &state.collection.filter,
            )
        } else {
            sort_track_indices(
                &context_items,
                state.collection.sort,
                state.collection.dir,
                &state.collection.filter,
            )
        };

        let total_secs = sum_track_durations_secs(&all_track_refs);
        let is_filtered = !state.collection.filter.trim().is_empty();
        let count_label = format_track_count(
            all_track_refs.len(),
            indices.len(),
            total_secs,
            is_filtered,
            kind,
        );

        let mut tracks_col = Column::new().spacing(12.0).width(Length::Fill);
        tracks_col = tracks_col.push(build_filter_bar(
            &state.collection.filter,
            count_label,
            palette,
        ));

        let table_config = TrackTableConfig {
            numbered: kind == ItemKind::Album,
            show_cover: kind != ItemKind::Album,
            show_album: kind == ItemKind::Playlist,
            show_plays: kind == ItemKind::Album,
            sortable: true,
            sort: state.collection.sort,
            dir: state.collection.dir,
        };

        let playlist_id_owned = header_playlist_id.map(str::to_owned);

        if indices.is_empty() {
            tracks_col = tracks_col.push(empty_filter_results(&state.collection.filter, palette));
        } else if track_sections.len() == 1 {
            let primary_items = track_sections[0].items.as_slice();
            let play_context = context_items;
            let play_pid = playlist_id_owned;

            let callbacks = TrackRowCallbacks::new(
                move |_idx, item| {
                    track_play_message(state, item, &play_context, play_pid.as_deref())
                },
                move |_idx, item| track_like_message(state, item),
                |target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()),
                |target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()),
                |_idx, item| UiMessage::OpenItemContextMenu {
                    item: item.clone(),
                    anchor_x: 0.0,
                    anchor_y: 0.0,
                },
                UiMessage::CollectionSortClicked,
            );

            tracks_col = tracks_col.push(track_table(
                primary_items,
                Some(&indices),
                table_config,
                &state.images,
                palette,
                move |_idx, item| build_row_state(state, item),
                callbacks,
            ));
        } else {
            tracks_col = tracks_col.push(build_multi_section_track_table(
                state,
                &all_track_refs,
                &indices,
                &context_items,
                playlist_id_owned.as_deref(),
                table_config,
                palette,
            ));
        }

        if has_continuation {
            tracks_col = tracks_col.push(load_more_button(state.collection.loading_more, palette));
        }

        content = content.push(tracks_col);
    } else {
        if has_continuation {
            content = content.push(load_more_button(state.collection.loading_more, palette));
        }
        if extra_sections.is_empty() {
            content = content.push(empty_tracks_placeholder(kind, palette));
        }
    }

    // 4. Trailing Related / More-by-Artist / Other Versions Card Sections
    for section in extra_sections {
        content = content.push(build_extra_section(state, section, palette));
    }

    wrap_in_page_scroll(content.into(), palette)
}

// ---------------------------------------------------------------------------
// Header & Editable Playlist Strip
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn build_header_block<'a>(
    state: &'a UiState,
    header: Option<&'a Header>,
    kind: ItemKind,
    browse_id: &'a str,
    tracks: &[&'a Item],
    track_ids: &[String],
    download_progress: CollectionDownloadProgress,
    is_playing: bool,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let kind_label = collection_kind_label(kind);

    let title = header
        .map(|h| h.title.as_str())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(kind_label);

    let subtitle = header.and_then(|h| {
        h.subtitle
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| h.by.first().map(|link| link.text.as_str()))
    });

    let description = header.and_then(|h| h.description.as_deref());
    let facts: &'a [String] = header.map_or(&[], |h| h.facts.as_slice());

    let cover_url = header
        .and_then(|h| best_thumbnail(&h.thumbs, 400))
        .or_else(|| tracks.first().and_then(|t| best_thumbnail(&t.thumbs, 400)));

    let has_playable_tracks = !track_ids.is_empty();
    let can_play =
        has_playable_tracks || header.is_some_and(|h| h.play.is_some() || h.playlist_id.is_some());
    let can_shuffle = has_playable_tracks
        || header.is_some_and(|h| h.shuffle.is_some() || h.playlist_id.is_some());

    let on_play = can_play.then_some(if is_playing {
        UiMessage::TogglePlayPause
    } else {
        UiMessage::PlayCollection { shuffle: false }
    });
    let on_shuffle = can_shuffle.then_some(UiMessage::PlayCollection { shuffle: true });
    let on_toggle_save = header
        .and_then(|h| h.saved)
        .map(|_| UiMessage::ToggleSaveCollection);
    let on_download =
        collection_download_action(download_progress, browse_id, !track_ids.is_empty());
    let on_toggle_pin = Some(UiMessage::TogglePinCurrentHeader);
    let on_menu = header.map(|h| UiMessage::OpenItemContextMenu {
        item: collection_header_item(h, browse_id, kind),
        anchor_x: 0.0,
        anchor_y: 0.0,
    });

    let props = CollectionHeaderProps {
        kind_label,
        title,
        subtitle,
        description,
        facts,
        cover_url,
        is_playing,
        is_saved: header.and_then(|h| h.saved),
        is_pinned: state.is_pinned(browse_id),
        download_progress: Some(download_progress),
    };

    let actions = CollectionHeaderActions {
        on_play,
        on_shuffle,
        on_toggle_save,
        on_download,
        on_toggle_pin,
        on_menu,
    };

    let hero = collection_header(props, &state.images, palette, actions);

    let utility_strip = header.and_then(|h| build_header_utility_strip(state, h, browse_id));

    if let Some(strip) = utility_strip {
        column![hero, strip]
            .spacing(10.0)
            .width(Length::Fill)
            .into()
    } else {
        hero
    }
}

/// Renders clickable creator links (when present on the header) and, for
/// user-editable playlists (`header.editable`), secondary `"Rename"` and
/// `"Delete playlist"` ghost buttons cleanly beneath the header action bar.
fn build_header_utility_strip<'a>(
    state: &'a UiState,
    header: &'a Header,
    browse_id: &'a str,
) -> Option<Element<'a, UiMessage>> {
    let palette = state.palette;

    let show_creators = !header.by.is_empty()
        && (header.by.iter().any(|link| link.browse.is_some())
            || header.subtitle.as_deref().is_none_or(|sub| {
                header
                    .by
                    .first()
                    .is_some_and(|first| !sub.contains(&first.text))
            }));

    if !header.editable && !show_creators {
        return None;
    }

    let mut strip = Row::new()
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    if show_creators {
        let mut by_row = Row::new().spacing(8.0).align_y(Vertical::Center);

        if let Some(avatar_url) = best_thumbnail(&header.by_thumbs, 64) {
            by_row = by_row.push(cover(
                Some(avatar_url),
                24.0,
                12.0,
                true,
                &state.images,
                palette,
            ));
        } else {
            by_row = by_row.push(icons::user(13.0, palette.ink3));
        }

        let mut links_row = Row::new().spacing(0.0).align_y(Vertical::Center);
        for (idx, creator) in header.by.iter().enumerate() {
            if idx > 0 {
                links_row = links_row.push(
                    text(", ")
                        .size(13.0)
                        .color(palette.ink3)
                        .wrapping(text::Wrapping::None),
                );
            }

            if let Some(target) = creator.browse.as_ref() {
                let link_btn = button(
                    text(creator.text.as_str())
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .wrapping(text::Wrapping::None),
                )
                .padding([3.0_f32, 6.0_f32])
                .style(theme::ghost_button_style(palette))
                .on_press(UiMessage::OpenBrowse(target.clone()));
                links_row = links_row.push(link_btn);
            } else {
                links_row = links_row.push(
                    text(creator.text.as_str())
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.ink2)
                        .wrapping(text::Wrapping::None),
                );
            }
        }

        by_row = by_row.push(links_row);
        strip = strip.push(by_row);
    }

    if header.editable {
        if show_creators {
            strip = strip.push(space::horizontal());
        }

        let playlist_id = header
            .playlist_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| normalize_playlist_id(browse_id).to_owned());

        let rename_btn = button(
            row![
                icons::pencil(14.0, palette.ink2),
                text("Rename")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center),
        )
        .padding([7.0_f32, 12.0_f32])
        .style(theme::ghost_button_style(palette))
        .on_press(UiMessage::OpenRenamePlaylistModal {
            playlist_id: playlist_id.clone(),
            title: header.title.clone(),
            description: header.description.clone().unwrap_or_default(),
        });

        let delete_btn = button(
            row![
                icons::trash(14.0, palette.danger),
                text("Delete playlist")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center),
        )
        .padding([7.0_f32, 12.0_f32])
        .style(danger_ghost_button_style(palette))
        .on_press(UiMessage::RequestDeletePlaylist {
            playlist_id,
            title: header.title.clone(),
        });

        strip = strip.push(
            row![rename_btn, delete_btn]
                .spacing(6.0)
                .align_y(Vertical::Center),
        );
    }

    Some(
        container(strip)
            .padding(Padding {
                top: 0.0,
                right: 4.0,
                bottom: 0.0,
                left: 4.0,
            })
            .width(Length::Fill)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Local Filter & Track Count Bar
// ---------------------------------------------------------------------------

fn build_filter_bar(filter: &str, count_label: String, palette: Palette) -> Element<'_, UiMessage> {
    let has_filter = !filter.is_empty();

    let mut search_row = Row::new()
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(icons::search(
            14.0,
            if has_filter {
                palette.accent
            } else {
                palette.ink3
            },
        ))
        .push(
            text_input("Filter tracks…", filter)
                .id(COLLECTION_FILTER_INPUT_ID)
                .padding([7.0_f32, 2.0_f32])
                .size(13.5)
                .width(Length::Fill)
                .style(filter_input_style(palette))
                .on_input(UiMessage::CollectionFilterChanged),
        );

    if has_filter {
        let clear_btn = button(
            container(icons::close(13.0, palette.ink2))
                .center_x(Length::Fixed(22.0))
                .center_y(Length::Fixed(22.0)),
        )
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0))
        .padding(Padding::ZERO)
        .style(theme::ghost_button_style(palette))
        .on_press(UiMessage::CollectionFilterChanged(String::new()));

        search_row = search_row.push(clear_btn);
    }

    let search_box = container(search_row)
        .width(Length::Fill)
        .max_width(320.0)
        .padding(Padding {
            top: 2.0,
            right: 8.0,
            bottom: 2.0,
            left: 11.0,
        })
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            border: Border {
                color: if has_filter {
                    palette.accent.scale_alpha(0.55)
                } else {
                    palette.border
                },
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        });

    let count_el = text(count_label)
        .size(12.5)
        .font(FONT_MEDIUM)
        .color(palette.ink3)
        .wrapping(text::Wrapping::None);

    row![search_box, space::horizontal(), count_el]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Multi-Section Track Table Fallback & Continuation
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn build_multi_section_track_table<'a>(
    state: &'a UiState,
    track_refs: &[&'a Item],
    indices: &[usize],
    context_items: &[Item],
    playlist_id: Option<&str>,
    config: TrackTableConfig,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut rows = Column::with_capacity(indices.len() + 2)
        .width(Length::Fill)
        .spacing(2.0);

    rows = rows.push(track_table_header(
        config,
        palette,
        UiMessage::CollectionSortClicked,
    ));
    rows = rows.push(Space::new().height(Length::Fixed(2.0)));

    for &orig_idx in indices {
        let Some(&item) = track_refs.get(orig_idx) else {
            continue;
        };

        let row_state = build_row_state(state, item);
        let track_num = config.numbered.then_some(orig_idx + 1);
        let opts = row_state.into_options(track_num, config);

        let play_msg = track_play_message(state, item, context_items, playlist_id);
        let like_msg = track_like_message(state, item);
        let menu_msg = UiMessage::OpenItemContextMenu {
            item: item.clone(),
            anchor_x: 0.0,
            anchor_y: 0.0,
        };

        rows = rows.push(track_row(
            item,
            opts,
            &state.images,
            palette,
            play_msg,
            like_msg,
            |target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()),
            |target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()),
            menu_msg,
        ));
    }

    rows.into()
}

fn load_more_button<'a>(loading_more: bool, palette: Palette) -> Element<'a, UiMessage> {
    let label = if loading_more {
        "Loading more…"
    } else {
        "Load more"
    };

    let mut inner = Row::new().spacing(7.0).align_y(Vertical::Center);
    if !loading_more {
        inner = inner.push(icons::chevron_down(14.0, palette.ink));
    }
    inner = inner.push(
        text(label)
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None),
    );

    let btn = button(inner)
        .padding([9.0_f32, 18.0_f32])
        .style(theme::pill_button_style(palette, false))
        .on_press_maybe((!loading_more).then_some(UiMessage::LoadMorePage));

    container(btn)
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 4.0,
            left: 0.0,
        })
        .align_x(Horizontal::Center)
        .into()
}

fn empty_filter_results<'a>(filter: &str, palette: Palette) -> Element<'a, UiMessage> {
    let subtitle = format!("No tracks match \"{}\".", filter.trim());

    let clear_btn = button(
        text("Clear filter")
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None),
    )
    .padding([7.0_f32, 16.0_f32])
    .style(theme::pill_button_style(palette, false))
    .on_press(UiMessage::CollectionFilterChanged(String::new()));

    let body = column![
        icons::search(22.0, palette.ink3),
        text("No matching tracks")
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(palette.ink),
        text(subtitle)
            .size(13.0)
            .color(palette.ink3)
            .wrapping(text::Wrapping::WordOrGlyph),
        clear_btn,
    ]
    .spacing(8.0)
    .align_x(Alignment::Center);

    container(body)
        .width(Length::Fill)
        .padding([32.0_f32, 16.0_f32])
        .align_x(Horizontal::Center)
        .style(move |_theme| container::Style {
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

fn empty_tracks_placeholder<'a>(kind: ItemKind, palette: Palette) -> Element<'a, UiMessage> {
    let (heading, body) = match kind {
        ItemKind::Playlist => (
            "No tracks in this playlist yet",
            "Add songs or episodes from anywhere in your library to see them here.",
        ),
        ItemKind::Podcast => (
            "No episodes available",
            "Episodes for this podcast will appear here once published.",
        ),
        _ => (
            "No tracks available",
            "This collection does not currently list any playable tracks.",
        ),
    };

    let inner = column![
        icons::list_music(24.0, palette.ink3),
        text(heading)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(palette.ink),
        text(body)
            .size(13.0)
            .color(palette.ink3)
            .align_x(Horizontal::Center)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(8.0)
    .max_width(400.0)
    .align_x(Alignment::Center);

    container(inner)
        .width(Length::Fill)
        .padding([36.0_f32, 20.0_f32])
        .align_x(Horizontal::Center)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Extra Related / More-by-Artist Card Sections
// ---------------------------------------------------------------------------

fn build_extra_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new().spacing(12.0).width(Length::Fill);

    let has_header = section
        .title
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty())
        || section
            .strapline
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        || section.more.is_some();

    if has_header {
        let heading = section
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or("More like this");
        col = col.push(section_header(
            section.strapline.as_deref(),
            heading,
            Some("See all"),
            section
                .more
                .as_ref()
                .map(|target| UiMessage::OpenBrowse(target.clone())),
            palette,
        ));
    }

    if section.layout == SectionLayout::Message
        && let Some(msg) = section.text.as_deref().filter(|t| !t.trim().is_empty())
    {
        let note = container(
            row![
                icons::info(16.0, palette.ink3),
                text(msg)
                    .size(13.5)
                    .line_height(1.45)
                    .color(palette.ink2)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .width(Length::Fill),
            ]
            .spacing(10.0)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding([12.0_f32, 16.0_f32])
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        });
        col = col.push(note);
    }

    if !section.items.is_empty() {
        let cards: Vec<Element<'a, UiMessage>> = section
            .items
            .iter()
            .map(|item| build_shelf_card(state, item, palette))
            .collect();
        col = col.push(card_shelf(cards, CARD_SHELF_SPACING));
    }

    col.into()
}

fn build_shelf_card<'a>(
    state: &'a UiState,
    item: &'a Item,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let is_current = is_item_current(state, item);
    let is_playing = is_current && state.is_playing();
    let is_downloaded = is_item_downloaded(state, item);

    let on_open = if let Some(target) = item.browse.as_ref() {
        UiMessage::OpenBrowse(target.clone())
    } else if let Some(ep) = item.play.as_ref() {
        UiMessage::PlayWatchEndpoint(ep.clone())
    } else if item.kind.is_playable_track() && item_video_id(item).is_some() {
        UiMessage::PlayItem {
            item: item.clone(),
            context_items: vec![item.clone()],
            playlist_id: item.playlist_id.clone(),
        }
    } else {
        UiMessage::Noop
    };

    let on_play = if is_playing {
        Some(UiMessage::TogglePlayPause)
    } else if let Some(ep) = item.play.as_ref() {
        Some(UiMessage::PlayWatchEndpoint(ep.clone()))
    } else if let Some(ep) = item.shuffle.as_ref() {
        Some(UiMessage::PlayWatchEndpoint(ep.clone()))
    } else if item.kind.is_playable_track() && item_video_id(item).is_some() {
        Some(UiMessage::PlayItem {
            item: item.clone(),
            context_items: vec![item.clone()],
            playlist_id: item.playlist_id.clone(),
        })
    } else {
        None
    };

    let actions = CardActions {
        on_open,
        on_play,
        on_menu: Some(UiMessage::OpenItemContextMenu {
            item: item.clone(),
            anchor_x: 0.0,
            anchor_y: 0.0,
        }),
    };

    card(
        item,
        CARD_SHELF_WIDTH,
        is_current,
        is_playing,
        is_downloaded,
        &state.images,
        palette,
        actions,
    )
}

// ---------------------------------------------------------------------------
// Loading & Error States
// ---------------------------------------------------------------------------

fn loading_view<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let cover_ph = skeleton_block(Length::Fixed(200.0), 200.0, 14.0, palette.raise);

    let actions_ph = row![
        skeleton_block(Length::Fixed(48.0), 48.0, 24.0, palette.raise),
        skeleton_block(Length::Fixed(104.0), 38.0, 19.0, palette.raise),
        skeleton_block(
            Length::Fixed(92.0),
            38.0,
            19.0,
            palette.raise.scale_alpha(0.75)
        ),
        skeleton_block(
            Length::Fixed(116.0),
            38.0,
            19.0,
            palette.raise.scale_alpha(0.75)
        ),
    ]
    .spacing(10.0)
    .align_y(Vertical::Center);

    let info_ph = column![
        skeleton_block(
            Length::Fixed(72.0),
            11.0,
            5.0,
            palette.raise.scale_alpha(0.7)
        ),
        skeleton_block(Length::Fixed(280.0), 30.0, 8.0, palette.raise),
        skeleton_block(
            Length::Fixed(190.0),
            14.0,
            6.0,
            palette.raise.scale_alpha(0.75)
        ),
        skeleton_block(
            Length::Fixed(150.0),
            12.0,
            5.0,
            palette.raise.scale_alpha(0.55)
        ),
        Space::new().height(Length::Fixed(6.0)),
        actions_ph,
    ]
    .spacing(10.0)
    .width(Length::Fill);

    let header_ph = container(
        row![cover_ph, info_ph]
            .spacing(24.0)
            .align_y(Vertical::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([20.0_f32, 24.0_f32])
    .style(move |_theme| container::Style {
        background: Some(Background::Color(palette.surface)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 16.0.into(),
        },
        ..container::Style::default()
    });

    let body = column![header_ph, skeleton_rows(10, palette)]
        .spacing(20.0)
        .width(Length::Fill);

    wrap_in_page_scroll(body.into(), palette)
}

fn full_error_view(error: &str, palette: Palette) -> Element<'_, UiMessage> {
    let bg_alpha = if palette.dark { 0.12 } else { 0.08 };

    let retry_btn = button(
        row![
            icons::refresh(14.0, palette.on_accent),
            text("Retry")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Vertical::Center),
    )
    .padding([9.0_f32, 20.0_f32])
    .style(theme::accent_button_style(palette))
    .on_press(UiMessage::RefreshPage);

    let badge = container(icons::alert(24.0, palette.danger))
        .center_x(Length::Fixed(56.0))
        .center_y(Length::Fixed(56.0))
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.danger.scale_alpha(bg_alpha))),
            border: Border {
                color: palette.danger.scale_alpha(0.35),
                width: 1.0,
                radius: 28.0.into(),
            },
            ..container::Style::default()
        });

    let card_body = column![
        badge,
        text("Couldn't load this collection")
            .size(18.0)
            .font(FONT_BOLD)
            .color(palette.ink)
            .align_x(Horizontal::Center),
        text(error)
            .size(13.5)
            .line_height(1.45)
            .color(palette.ink2)
            .align_x(Horizontal::Center)
            .wrapping(text::Wrapping::WordOrGlyph),
        container(retry_btn).padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }),
    ]
    .spacing(10.0)
    .max_width(440.0)
    .align_x(Alignment::Center);

    let banner = container(card_body)
        .padding([28.0_f32, 32.0_f32])
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            border: Border {
                color: palette.danger.scale_alpha(0.32),
                width: 1.0,
                radius: 16.0.into(),
            },
            ..container::Style::default()
        });

    container(banner)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([40.0_f32, 24.0_f32])
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

fn inline_retry_banner(error: &str, palette: Palette) -> Element<'_, UiMessage> {
    let bg_alpha = if palette.dark { 0.14 } else { 0.09 };

    let retry_btn = button(
        row![
            icons::refresh(13.0, palette.ink),
            text("Retry")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Vertical::Center),
    )
    .padding([6.0_f32, 12.0_f32])
    .style(theme::pill_button_style(palette, false))
    .on_press(UiMessage::RefreshPage);

    let banner_row = row![
        icons::alert(16.0, palette.danger),
        text(error)
            .size(13.0)
            .color(palette.ink)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
        retry_btn,
    ]
    .spacing(10.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(banner_row)
        .width(Length::Fill)
        .padding([10.0_f32, 14.0_f32])
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.danger.scale_alpha(bg_alpha))),
            border: Border {
                color: palette.danger.scale_alpha(0.38),
                width: 1.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn refreshing_strip<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(
        row![
            icons::refresh(13.0, palette.accent),
            text("Updating collection…")
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(palette.ink2),
        ]
        .spacing(8.0)
        .align_y(Vertical::Center),
    )
    .padding([6.0_f32, 12.0_f32])
    .style(move |_theme| container::Style {
        background: Some(Background::Color(palette.surface)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

// ---------------------------------------------------------------------------
// Pure Helpers & Widget Styles
// ---------------------------------------------------------------------------

fn wrap_in_page_scroll(body: Element<'_, UiMessage>, palette: Palette) -> Element<'_, UiMessage> {
    let padded = container(body).width(Length::Fill).padding(PAGE_PADDING);

    scrollable(padded)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .scroller_width(6.0)
                .margin(2.0),
        ))
        .style(theme::subtle_scrollable_style(palette))
        .into()
}

fn skeleton_block<'a>(
    width: Length,
    height: f32,
    radius: f32,
    fill: Color,
) -> Element<'a, UiMessage> {
    container(space())
        .width(width)
        .height(Length::Fixed(height))
        .style(move |_theme| container::Style {
            background: Some(Background::Color(fill)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(radius),
            },
            ..container::Style::default()
        })
        .into()
}

fn filter_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: p.ink3,
        placeholder: p.ink3,
        value: match status {
            text_input::Status::Disabled => p.ink3,
            _ => p.ink,
        },
        selection,
    }
}

fn danger_ghost_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if p.dark { 0.16 } else { 0.11 };
    let press_alpha = if p.dark { 0.24 } else { 0.18 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.danger,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(hover_alpha))),
                text_color: p.danger,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(press_alpha))),
                text_color: p.danger,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.danger.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn partition_sections(sections: &[Section]) -> (Vec<&Section>, Vec<&Section>) {
    let mut track_sections = Vec::new();
    let mut extra_sections = Vec::new();

    for section in sections {
        if section.layout == SectionLayout::Tracks {
            if !section.items.is_empty() {
                track_sections.push(section);
            }
        } else if !section.items.is_empty()
            || section
                .text
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty())
        {
            extra_sections.push(section);
        }
    }

    (track_sections, extra_sections)
}

fn resolve_collection_kind(header: Option<&Header>, browse_id: &str) -> ItemKind {
    match header.map(|h| h.kind) {
        Some(kind) if kind != ItemKind::Other => kind,
        _ => {
            let inferred = kind_of_browse(browse_id);
            if inferred == ItemKind::Other {
                ItemKind::Playlist
            } else {
                inferred
            }
        }
    }
}

fn collection_kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Album => "Album",
        ItemKind::Playlist => "Playlist",
        ItemKind::Podcast => "Podcast",
        ItemKind::Artist => "Artist",
        ItemKind::Song => "Single",
        ItemKind::Video => "Video",
        ItemKind::Episode => "Episode",
        ItemKind::Mood => "Mood",
        ItemKind::Other => "Collection",
    }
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

fn is_collection_current(
    state: &UiState,
    browse_id: &str,
    header_playlist_id: Option<&str>,
    tracks: &[&Item],
) -> bool {
    let normalized_browse = normalize_playlist_id(browse_id);
    let normalized_header_pid = header_playlist_id
        .map(normalize_playlist_id)
        .filter(|id| !id.is_empty());

    let active_pid = state
        .player
        .playlist_id
        .as_deref()
        .or_else(|| {
            state
                .player
                .track
                .as_ref()
                .and_then(|track| track.playlist_id.as_deref())
        })
        .map(normalize_playlist_id)
        .filter(|id| !id.is_empty());

    if let Some(playing_pid) = active_pid
        && (normalized_header_pid == Some(playing_pid)
            || (!normalized_browse.is_empty() && normalized_browse == playing_pid))
    {
        return true;
    }

    if let Some(current_video_id) = state
        .player
        .track
        .as_ref()
        .map(|track| track.id.as_str())
        .filter(|id| !id.is_empty())
    {
        return tracks
            .iter()
            .any(|item| item_video_id(item) == Some(current_video_id));
    }

    false
}

fn is_item_current(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item)
        && state.is_track_current(vid)
    {
        return true;
    }

    let active_pid = state
        .player
        .playlist_id
        .as_deref()
        .or_else(|| {
            state
                .player
                .track
                .as_ref()
                .and_then(|track| track.playlist_id.as_deref())
        })
        .map(normalize_playlist_id)
        .filter(|id| !id.is_empty());

    let Some(playing_pid) = active_pid else {
        return false;
    };

    let item_pid = item
        .playlist_id
        .as_deref()
        .or_else(|| item.play.as_ref().and_then(|ep| ep.playlist_id.as_deref()))
        .or_else(|| item.browse.as_ref().map(|b| b.id.as_str()))
        .map(normalize_playlist_id)
        .filter(|id| !id.is_empty());

    item_pid == Some(playing_pid)
}

fn is_item_downloaded(state: &UiState, item: &Item) -> bool {
    if let Some(vid) = item_video_id(item) {
        return state.is_track_downloaded(vid);
    }
    item.browse
        .as_ref()
        .is_some_and(|b| state.downloads.collections.contains_key(&b.id))
}

fn collection_download_action(
    progress: CollectionDownloadProgress,
    browse_id: &str,
    has_tracks: bool,
) -> Option<UiMessage> {
    if !has_tracks {
        return None;
    }

    match progress.state {
        CollectionDownloadState::Downloading => {
            Some(UiMessage::CancelDownloadCollection(browse_id.to_owned()))
        }
        CollectionDownloadState::Done => Some(UiMessage::Navigate(Route::Downloads {
            collection_id: Some(browse_id.to_owned()),
        })),
        CollectionDownloadState::None | CollectionDownloadState::Partial => {
            Some(UiMessage::DownloadCurrentCollection)
        }
    }
}

fn collection_header_item(header: &Header, browse_id: &str, kind: ItemKind) -> Item {
    Item {
        key: format!("collection:{browse_id}"),
        kind,
        title: header.title.clone(),
        artists: header.by.clone(),
        album: None,
        details: header
            .facts
            .iter()
            .map(|fact| Link {
                text: fact.clone(),
                browse: None,
            })
            .collect(),
        thumbs: header.thumbs.clone(),
        duration: None,
        plays: None,
        explicit: false,
        unavailable: false,
        video_id: None,
        playlist_id: header.playlist_id.clone(),
        set_video_id: None,
        play: header.play.clone(),
        shuffle: header.shuffle.clone(),
        radio: header.radio.clone(),
        browse: Some(BrowseTarget {
            id: browse_id.to_owned(),
            params: None,
            kind: Some(kind),
        }),
        like_status: None,
        in_library: header.saved,
        library_tokens: None,
    }
}

fn build_row_state(state: &UiState, item: &Item) -> TrackRowState {
    let vid = item_video_id(item);
    let is_current = vid.is_some_and(|id| state.is_track_current(id));
    let is_playing = is_current && state.is_playing();
    let is_downloaded = vid.is_some_and(|id| state.is_track_downloaded(id));
    let download_progress = vid.and_then(|id| state.track_download_progress(id));
    let is_downloading = download_progress.is_some();
    let fallback_like = item.like_status.unwrap_or(LikeStatus::Unknown);
    let is_liked = vid
        .map(|id| state.effective_like(id, fallback_like) == LikeStatus::Like)
        .unwrap_or(fallback_like == LikeStatus::Like);

    TrackRowState {
        is_current,
        is_playing,
        is_downloaded,
        is_downloading,
        download_progress,
        is_liked,
        is_selected: false,
        phase: state.anim_time * 3.2,
    }
}

fn track_play_message(
    state: &UiState,
    item: &Item,
    context_items: &[Item],
    playlist_id: Option<&str>,
) -> UiMessage {
    let is_current = item_video_id(item).is_some_and(|id| state.is_track_current(id));
    if is_current
        && matches!(
            state.player.state,
            PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Buffering
        )
    {
        return UiMessage::TogglePlayPause;
    }

    UiMessage::PlayItem {
        item: item.clone(),
        context_items: context_items.to_vec(),
        playlist_id: playlist_id.map(str::to_owned),
    }
}

fn track_like_message(state: &UiState, item: &Item) -> Option<UiMessage> {
    if item.unavailable {
        return None;
    }
    let vid = item_video_id(item)?;
    let current = state.effective_like(vid, item.like_status.unwrap_or(LikeStatus::Unknown));
    let next = if current == LikeStatus::Like {
        LikeStatus::Indifferent
    } else {
        LikeStatus::Like
    };
    Some(UiMessage::ToggleLikeVideo(vid.to_owned(), next))
}

fn sum_track_durations_secs(tracks: &[&Item]) -> u64 {
    tracks
        .iter()
        .filter_map(|item| item.duration.as_deref())
        .map(|raw| u64::from(parse_duration_str(raw)))
        .sum()
}

fn format_track_count(
    total: usize,
    shown: usize,
    total_secs: u64,
    is_filtered: bool,
    kind: ItemKind,
) -> String {
    let unit = match (kind, total == 1) {
        (ItemKind::Podcast, true) => "episode",
        (ItemKind::Podcast, false) => "episodes",
        (_, true) => "track",
        (_, false) => "tracks",
    };

    if is_filtered {
        format!("{shown} of {total} {unit}")
    } else if total_secs > 0 {
        format!("{total} {unit} · {}", duration_text(total_secs))
    } else {
        format!("{total} {unit}")
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use crate::widgets::track_table::{SortDir, TrackSort};
    use ytmusic_core::{
        DownloadJob, DownloadJobStatus, DownloadedTrack, Track, VideoType, WatchEndpoint,
    };

    fn sample_track(id: &str, title: &str, artist: &str, duration: &str) -> Item {
        Item {
            key: format!("track:{id}"),
            kind: ItemKind::Song,
            title: title.to_owned(),
            artists: vec![Link {
                text: artist.to_owned(),
                browse: Some(BrowseTarget {
                    id: format!("UC_{artist}"),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Midnight Signals".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_album1".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            details: Vec::new(),
            thumbs: Vec::new(),
            duration: Some(duration.to_owned()),
            plays: Some("1.2M".to_owned()),
            explicit: false,
            unavailable: false,
            video_id: Some(id.to_owned()),
            playlist_id: Some("OLAK5uy_album1".to_owned()),
            set_video_id: None,
            play: Some(WatchEndpoint {
                video_id: Some(id.to_owned()),
                playlist_id: Some("OLAK5uy_album1".to_owned()),
                params: None,
                index: None,
            }),
            shuffle: None,
            radio: None,
            browse: None,
            like_status: Some(LikeStatus::Indifferent),
            in_library: None,
            library_tokens: None,
        }
    }

    fn sample_header(kind: ItemKind, editable: bool) -> Header {
        Header {
            kind,
            title: "Midnight Signals".to_owned(),
            subtitle: Some("Album · 2025".to_owned()),
            description: Some("Late-night synth excursions recorded live in studio.".to_owned()),
            by: vec![Link {
                text: "Aurelia".to_owned(),
                browse: Some(BrowseTarget {
                    id: "UC_aurelia".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            by_thumbs: Vec::new(),
            facts: vec!["3 songs".to_owned(), "12 minutes".to_owned()],
            thumbs: Vec::new(),
            playlist_id: Some("OLAK5uy_album1".to_owned()),
            play: Some(WatchEndpoint {
                video_id: None,
                playlist_id: Some("OLAK5uy_album1".to_owned()),
                params: None,
                index: None,
            }),
            shuffle: None,
            radio: None,
            editable,
            saved: (!editable).then_some(false),
            channel: None,
        }
    }

    fn sample_page(kind: ItemKind, editable: bool) -> Page {
        let tracks = vec![
            sample_track("vid1", "Aurora Drift", "Aurelia", "4:00"),
            sample_track("vid2", "Glass Harbor", "Aurelia", "3:30"),
            sample_track("vid3", "Solar Echo", "Aurelia", "4:30"),
        ];

        let related_item = Item {
            key: "card:album2".to_owned(),
            kind: ItemKind::Album,
            title: "Daylight Signals".to_owned(),
            artists: vec![Link {
                text: "Aurelia".to_owned(),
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
            playlist_id: Some("OLAK5uy_album2".to_owned()),
            set_video_id: None,
            play: None,
            shuffle: None,
            radio: None,
            browse: Some(BrowseTarget {
                id: "MPREb_album2".to_owned(),
                params: None,
                kind: Some(ItemKind::Album),
            }),
            like_status: None,
            in_library: None,
            library_tokens: None,
        };

        Page {
            header: Some(sample_header(kind, editable)),
            chips: Vec::new(),
            sections: vec![
                Section {
                    key: "tracks".to_owned(),
                    title: None,
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: tracks,
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "more".to_owned(),
                    title: Some("More from Aurelia".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Cards,
                    items: vec![related_item],
                    more: Some(BrowseTarget {
                        id: "UC_aurelia".to_owned(),
                        params: None,
                        kind: Some(ItemKind::Artist),
                    }),
                    continuation: None,
                },
            ],
            continuation: Some("cont-token-1".to_owned()),
        }
    }

    #[test]
    fn track_count_formatting_handles_unfiltered_filtered_and_podcasts() {
        assert_eq!(
            format_track_count(14, 14, 48 * 60, false, ItemKind::Album),
            "14 tracks · 48\u{00A0}min"
        );
        assert_eq!(
            format_track_count(14, 3, 48 * 60, true, ItemKind::Playlist),
            "3 of 14 tracks"
        );
        assert_eq!(
            format_track_count(1, 1, 0, false, ItemKind::Album),
            "1 track"
        );
        assert_eq!(
            format_track_count(5, 2, 3600, true, ItemKind::Podcast),
            "2 of 5 episodes"
        );
    }

    #[test]
    fn collection_download_action_maps_every_progress_state_cleanly() {
        let none = CollectionDownloadProgress {
            total: 3,
            done: 0,
            percent: 0,
            state: CollectionDownloadState::None,
        };
        assert!(matches!(
            collection_download_action(none, "MPREb_1", true),
            Some(UiMessage::DownloadCurrentCollection)
        ));
        assert!(collection_download_action(none, "MPREb_1", false).is_none());

        let downloading = CollectionDownloadProgress {
            total: 3,
            done: 1,
            percent: 42,
            state: CollectionDownloadState::Downloading,
        };
        assert!(matches!(
            collection_download_action(downloading, "MPREb_1", true),
            Some(UiMessage::CancelDownloadCollection(id)) if id == "MPREb_1"
        ));

        let partial = CollectionDownloadProgress {
            total: 3,
            done: 1,
            percent: 33,
            state: CollectionDownloadState::Partial,
        };
        assert!(matches!(
            collection_download_action(partial, "MPREb_1", true),
            Some(UiMessage::DownloadCurrentCollection)
        ));

        let done = CollectionDownloadProgress {
            total: 3,
            done: 3,
            percent: 100,
            state: CollectionDownloadState::Done,
        };
        assert!(matches!(
            collection_download_action(done, "MPREb_1", true),
            Some(UiMessage::Navigate(Route::Downloads {
                collection_id: Some(id)
            })) if id == "MPREb_1"
        ));
    }

    #[test]
    fn is_collection_current_matches_playlist_id_or_member_track() {
        let mut state = UiState::default();
        let t1 = sample_track("vid1", "Aurora Drift", "Aurelia", "4:00");
        let t2 = sample_track("vid2", "Glass Harbor", "Aurelia", "3:30");
        let refs = [&t1, &t2];

        assert!(!is_collection_current(
            &state,
            "VLPL_abc",
            Some("PL_abc"),
            &refs
        ));

        state.player.playlist_id = Some("PL_abc".to_owned());
        assert!(is_collection_current(
            &state,
            "VLPL_abc",
            Some("PL_abc"),
            &refs
        ));

        state.player.playlist_id = Some("PL_other".to_owned());
        state.player.track = Some(Track {
            id: "vid2".to_owned(),
            title: "Glass Harbor".to_owned(),
            author: "Aurelia".to_owned(),
            artists: Vec::new(),
            album: None,
            channel_id: None,
            duration_seconds: 210,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        });
        assert!(is_collection_current(
            &state,
            "MPREb_1",
            Some("OLAK5uy_other"),
            &refs
        ));
    }

    #[test]
    fn clicking_current_playing_track_toggles_play_pause_while_other_track_plays_item() {
        let mut state = UiState::default();
        state.player.state = PlaybackState::Playing;
        state.player.track = Some(Track {
            id: "vid1".to_owned(),
            title: "Aurora Drift".to_owned(),
            author: "Aurelia".to_owned(),
            artists: Vec::new(),
            album: None,
            channel_id: None,
            duration_seconds: 240,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: Some("OLAK5uy_album1".to_owned()),
        });

        let t1 = sample_track("vid1", "Aurora Drift", "Aurelia", "4:00");
        let t2 = sample_track("vid2", "Glass Harbor", "Aurelia", "3:30");
        let ctx = vec![t1.clone(), t2.clone()];

        assert!(matches!(
            track_play_message(&state, &t1, &ctx, Some("OLAK5uy_album1")),
            UiMessage::TogglePlayPause
        ));
        assert!(matches!(
            track_play_message(&state, &t2, &ctx, Some("OLAK5uy_album1")),
            UiMessage::PlayItem {
                item,
                context_items,
                playlist_id: Some(pid),
            } if item.video_id.as_deref() == Some("vid2")
                && context_items.len() == 2
                && pid == "OLAK5uy_album1"
        ));
    }

    #[test]
    fn collection_view_builds_cleanly_across_states_kinds_and_palettes() {
        for dark in [true, false] {
            let palette = Palette::build(Seed::DEFAULT, dark);

            // Loading state
            let mut loading_state = UiState {
                palette,
                page_loading: true,
                ..UiState::default()
            };
            let _ = collection_view(&loading_state, "MPREb_album1");

            // Full error state
            loading_state.page_loading = false;
            loading_state.page_error = Some("Network unreachable".to_owned());
            let _ = collection_view(&loading_state, "MPREb_album1");

            // Album, editable Playlist, and Podcast views
            for (kind, editable, bid) in [
                (ItemKind::Album, false, "MPREb_album1"),
                (ItemKind::Playlist, true, "VLPL_user1"),
                (ItemKind::Podcast, false, "MPSP_pod1"),
            ] {
                let mut state = UiState {
                    palette,
                    current_page: Some(sample_page(kind, editable)),
                    ..UiState::default()
                };
                state.collection.sort = TrackSort::Title;
                state.collection.dir = SortDir::Asc;

                // Downloading state
                state.downloads.tracks.insert(
                    "vid1".to_owned(),
                    DownloadedTrack {
                        video_id: "vid1".to_owned(),
                        title: "Aurora Drift".to_owned(),
                        artists: Vec::new(),
                        album: None,
                        duration_seconds: 240,
                        duration_text: "4:00".to_owned(),
                        file: "aurora [vid1].m4a".to_owned(),
                        cover: None,
                        size_bytes: 4_000_000,
                        format: "m4a".to_owned(),
                        bitrate_kbps: Some(256),
                        added_at_ms: 1,
                        collection_ids: vec![bid.to_owned()],
                    },
                );
                state.downloads.jobs.push(DownloadJob {
                    video_id: "vid2".to_owned(),
                    title: "Glass Harbor".to_owned(),
                    artist: "Aurelia".to_owned(),
                    thumb_url: None,
                    collection_id: Some(bid.to_owned()),
                    status: DownloadJobStatus::Downloading,
                    progress: 55,
                    speed: None,
                    error: None,
                });

                let _ = collection_view(&state, bid);

                // Filtered non-empty & filtered empty states
                state.collection.filter = "glass".to_owned();
                let _ = collection_view(&state, bid);

                state.collection.filter = "no-such-track".to_owned();
                let _ = collection_view(&state, bid);
            }
        }
    }
}

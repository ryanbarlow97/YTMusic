//! Album, playlist, and podcast collection detail view for `ytmusic-ui`.
//!
//! Mirrors Electron's `CollectionView.vue`, `CollectionHeader.vue`, and
//! `PageFrame.vue`: responsive `clamp(150px, 24cqw, 264px)` 14px-rounded cover
//! with float shadow, dramatic adaptive ExtraBold `FitTitle`, inline `.by`
//! creator links and facts, 58px accent play disc + 46px circular icon actions +
//! right-aligned inline filter pill (`height: 38px`, `10px` radius, `ink @ 0.09`,
//! zero border), unified sortable `TrackTable`, continuation pagination,
//! related shelves (`52px` top margin), and generous `132px` bottom clearance.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Space, button, column, container, row, scrollable, space, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Theme, Vector, border,
};
use ytmusic_core::{
    BrowseTarget, CollectionDownloadProgress, CollectionDownloadState, Header, Item, ItemKind,
    LikeStatus, Link, Page, PlaybackState, Route, Section, SectionLayout, best_thumbnail,
    collection_progress, duration_text, kind_of_browse, normalize_playlist_id, parse_duration_str,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::views::home_browse::{
    calm_section_title_and_strap, is_wide_video_items, main_pane_width, page_pad_x,
    render_cards_shelf_items, shelf_header,
};
use crate::widgets::controls::play_disc_button;
use crate::widgets::media::{chips_bar, cover, empty_state, fit_title, skeleton_rows};
use crate::widgets::track_table::{
    TrackRowCallbacks, TrackRowState, TrackTableConfig, sort_track_indices, track_row, track_table,
    track_table_header,
};

/// Stable widget ID for focusing the collection's local track filter input.
pub const COLLECTION_FILTER_INPUT_ID: &str = "ytmusic-collection-filter-input";

const FILTER_FIELD_HEIGHT: f32 = 38.0;
const BIG_ICON_SIZE: f32 = 46.0;
const PLAY_DISC_SIZE: f32 = 58.0;
const PAGE_PAD_BOTTOM: f32 = 132.0;

/// Renders the Album, Playlist, or Podcast collection detail view for `browse_id`.
pub fn collection_view<'a>(state: &'a UiState, browse_id: &'a str) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let pad_x = page_pad_x(state);

    if state.page_loading && state.current_page.is_none() {
        return loading_view(pad_x, palette);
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
                    .font(theme::FONT_SEMIBOLD)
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
// Loaded Collection View (CollectionView.vue + CollectionHeader.vue)
// ---------------------------------------------------------------------------

fn loaded_collection_view<'a>(
    state: &'a UiState,
    page: &'a Page,
    browse_id: &'a str,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let pad_x = page_pad_x(state);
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
                    .font(theme::FONT_SEMIBOLD)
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

    // Precompute filtered/sorted track indices and track count for the inline filter pill.
    let context_items: Vec<Item> = all_track_refs.iter().map(|item| (*item).clone()).collect();
    let indices = if all_track_refs.is_empty() {
        Vec::new()
    } else if track_sections.len() == 1 {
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
    let count_label = (!all_track_refs.is_empty()).then(|| {
        format_track_count(
            all_track_refs.len(),
            indices.len(),
            total_secs,
            is_filtered,
            kind,
        )
    });

    let mut content = Column::new().spacing(0.0).width(Length::Fill);

    if let Some(error) = state.page_error.as_deref() {
        content = content.push(
            container(inline_retry_banner(error, palette))
                .width(Length::Fill)
                .padding(Padding {
                    top: 16.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
        );
    } else if state.page_loading {
        content = content.push(
            container(refreshing_strip(palette))
                .width(Length::Fill)
                .padding(Padding {
                    top: 16.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
        );
    }

    // 1. CollectionHeader (hero cover + metadata + actions bar with inline filter pill)
    content = content.push(build_collection_header(
        state,
        header,
        kind,
        browse_id,
        &all_track_refs,
        &track_ids,
        download_progress,
        header_is_playing,
        !all_track_refs.is_empty(),
        count_label,
    ));

    // 2. Optional page filter chips (e.g. podcast season / topic selectors)
    if !page.chips.is_empty() {
        content = content.push(
            container(chips_bar(&page.chips, palette, |_idx, chip| {
                UiMessage::SelectChip(chip.browse.clone())
            }))
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 20.0,
                left: 0.0,
            }),
        );
    }

    // 3. Unified Sortable TrackTable + Continuation Pagination
    let has_continuation = page.continuation.is_some()
        || track_sections
            .iter()
            .any(|section| section.continuation.is_some());

    if !all_track_refs.is_empty() {
        let has_album = all_track_refs.iter().any(|item| {
            item.album
                .as_ref()
                .is_some_and(|a| !a.text.trim().is_empty())
        });
        let has_plays = all_track_refs
            .iter()
            .any(|item| item.plays.as_deref().is_some_and(|s| !s.trim().is_empty()));

        let table_config = TrackTableConfig {
            numbered: kind == ItemKind::Album,
            show_cover: kind != ItemKind::Album,
            show_album: kind != ItemKind::Album && has_album,
            show_plays: has_plays,
            sortable: true,
            sort: state.collection.sort,
            dir: state.collection.dir,
        };

        let playlist_id_owned = header_playlist_id.map(str::to_owned);
        let mut tracks_col = Column::new().spacing(12.0).width(Length::Fill);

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
            let editable = header.is_some_and(|h| h.editable);
            content = content.push(empty_tracks_placeholder(kind, editable, palette));
        }
    }

    // 4. Trailing Related / More-by-Artist / Other Versions Card Sections (`.others { margin-top: 52px }`)
    if !extra_sections.is_empty() {
        let mut related_col = Column::new().spacing(46.0).width(Length::Fill);
        for section in extra_sections {
            related_col = related_col.push(build_extra_section(state, section, palette));
        }
        content = content.push(container(related_col).width(Length::Fill).padding(Padding {
            top: 52.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    wrap_in_page_scroll(content.into(), pad_x, palette)
}

// ---------------------------------------------------------------------------
// CollectionHeader (CollectionHeader.vue + CollectionView.vue inline filter)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn build_collection_header<'a>(
    state: &'a UiState,
    header: Option<&'a Header>,
    kind: ItemKind,
    browse_id: &'a str,
    tracks: &[&'a Item],
    track_ids: &[String],
    download_progress: CollectionDownloadProgress,
    is_playing: bool,
    has_track_list: bool,
    count_label: Option<String>,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let pane_w = main_pane_width(state);
    let stacked = pane_w <= 560.0;
    let cover_size = if stacked {
        180.0
    } else {
        (pane_w * 0.24).clamp(150.0, 264.0).round()
    };
    let hero_gap = (pane_w * 0.03).clamp(20.0, 32.0).round();

    let kind_label = collection_kind_label(kind);
    let title = header
        .map(|h| h.title.as_str())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(kind_label);

    let cover_url = header
        .and_then(|h| best_thumbnail(&h.thumbs, 400))
        .or_else(|| tracks.first().and_then(|t| best_thumbnail(&t.thumbs, 400)));

    let cover_art = container(cover(
        cover_url,
        cover_size,
        14.0,
        false,
        &state.images,
        palette,
    ))
    .width(Length::Fixed(cover_size))
    .height(Length::Fixed(cover_size))
    .style(move |_theme: &Theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.48 } else { 0.20 }),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 38.0,
        },
        ..container::Style::default()
    });

    // Words block: `.type` + dramatic ExtraBold `FitTitle` + `.about` + `.by`
    let mut words = Column::new().spacing(0.0).width(Length::Fill);

    words = words.push(
        container(
            text(kind_label)
                .size(14.0)
                .font(theme::FONT_SEMIBOLD)
                .line_height(1.2_f32)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 8.0,
            left: 0.0,
        }),
    );

    let max_title_size = if pane_w >= 960.0 { 58.0 } else { 44.0 };
    words = words.push(fit_title(title, max_title_size, 26.0, palette.ink));

    if let Some(desc) = header
        .and_then(|h| h.description.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        words = words.push(
            container(
                text(truncate_description(desc, 220))
                    .size(14.0)
                    .line_height(1.45_f32)
                    .color(palette.ink.scale_alpha(0.74))
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .width(Length::Fill)
            .max_width(680.0)
            .padding(Padding {
                top: 14.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }

    if let Some(by_row) = build_by_metadata_row(state, header, palette) {
        words = words.push(container(by_row).width(Length::Fill).padding(Padding {
            top: 14.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    let hero: Element<'a, UiMessage> = if stacked {
        Column::new()
            .spacing(20.0)
            .width(Length::Fill)
            .push(cover_art)
            .push(words)
            .into()
    } else {
        row![cover_art, words]
            .spacing(hero_gap)
            .align_y(Vertical::Bottom)
            .width(Length::Fill)
            .into()
    };

    let hero_padded = container(hero).width(Length::Fill).padding(Padding {
        top: 44.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    // Actions bar (`padding: 26px 0 20px; gap: 10px`) + right-aligned inline filter pill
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

    let mut action_row = Row::new()
        .spacing(10.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    if can_play || can_shuffle {
        action_row = action_row.push(
            container(play_disc_button(
                is_playing,
                PLAY_DISC_SIZE,
                palette,
                on_play,
            ))
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }

    if can_shuffle {
        action_row = action_row.push(big_icon_button(
            icons::shuffle(22.0, palette.ink2).into(),
            false,
            palette,
            Some(UiMessage::PlayCollection { shuffle: true }),
        ));
    }

    if let Some(h) = header
        && let Some(saved) = h.saved
        && !h.editable
    {
        let icon = if saved {
            icons::bookmark_check(22.0, palette.accent)
        } else {
            icons::bookmark(22.0, palette.ink2)
        };
        action_row = action_row.push(big_icon_button(
            icon.into(),
            saved,
            palette,
            Some(UiMessage::ToggleSaveCollection),
        ));
    }

    if let Some(dl_action) =
        collection_download_action(download_progress, browse_id, !track_ids.is_empty())
    {
        action_row = action_row.push(build_download_action_control(
            download_progress,
            palette,
            dl_action,
        ));
    }

    let is_pinned = state.is_pinned(browse_id);
    action_row = action_row.push(big_icon_button(
        icons::pin(
            20.0,
            if is_pinned {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        is_pinned,
        palette,
        Some(UiMessage::TogglePinCurrentHeader),
    ));

    if let Some(h) = header {
        action_row = action_row.push(big_icon_button(
            icons::more(24.0, palette.ink2).into(),
            false,
            palette,
            Some(UiMessage::OpenItemContextMenu {
                item: collection_header_item(h, browse_id, kind),
                anchor_x: 0.0,
                anchor_y: 0.0,
            }),
        ));

        if h.editable {
            let playlist_id = h
                .playlist_id
                .clone()
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| normalize_playlist_id(browse_id).to_owned());

            let rename_btn = button(
                row![
                    icons::pencil(14.0, palette.ink2),
                    text("Rename")
                        .size(13.5)
                        .font(theme::FONT_MEDIUM)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Vertical::Center),
            )
            .padding([7.0_f32, 12.0_f32])
            .style(theme::ghost_button_style(palette))
            .on_press(UiMessage::OpenRenamePlaylistModal {
                playlist_id: playlist_id.clone(),
                title: h.title.clone(),
                description: h.description.clone().unwrap_or_default(),
            });

            let delete_btn = button(
                row![
                    icons::trash(14.0, palette.ink2),
                    text("Delete playlist")
                        .size(13.5)
                        .font(theme::FONT_MEDIUM)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Vertical::Center),
            )
            .padding([7.0_f32, 12.0_f32])
            .style(theme::ghost_button_style(palette))
            .on_press(UiMessage::RequestDeletePlaylist {
                playlist_id,
                title: h.title.clone(),
            });

            action_row = action_row.push(rename_btn).push(delete_btn);
        }
    }

    if has_track_list {
        action_row = action_row.push(space::horizontal());

        if let Some(count) = count_label
            && pane_w >= 860.0
        {
            action_row = action_row.push(
                text(count)
                    .size(13.0)
                    .font(theme::FONT_MEDIUM)
                    .color(palette.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            );
        }

        let filter_w = (pane_w * 0.42).clamp(168.0, 232.0).round();
        action_row = action_row.push(build_inline_filter_pill(
            &state.collection.filter,
            filter_w,
            palette,
        ));
    }

    let actions_bar = container(action_row.wrap().vertical_spacing(10.0))
        .width(Length::Fill)
        .padding(Padding {
            top: 26.0,
            right: 0.0,
            bottom: 20.0,
            left: 0.0,
        });

    column![hero_padded, actions_bar]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

fn build_by_metadata_row<'a>(
    state: &'a UiState,
    header: Option<&'a Header>,
    palette: Palette,
) -> Option<Element<'a, UiMessage>> {
    let header = header?;

    let facts_text = header
        .facts
        .iter()
        .map(|f| f.trim())
        .filter(|f| !f.is_empty())
        .collect::<Vec<_>>()
        .join(", ");

    let subtitle_fallback = header
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if header.by.is_empty() && facts_text.is_empty() && subtitle_fallback.is_none() {
        return None;
    }

    let mut by_row = Row::new().spacing(10.0).align_y(Vertical::Center);

    if let Some(avatar_url) = best_thumbnail(&header.by_thumbs, 64) {
        by_row = by_row.push(cover(
            Some(avatar_url),
            28.0,
            14.0,
            true,
            &state.images,
            palette,
        ));
    }

    if !header.by.is_empty() {
        let mut links_row = Row::new().spacing(0.0).align_y(Vertical::Center);
        for (idx, creator) in header.by.iter().enumerate() {
            if idx > 0 {
                links_row = links_row.push(
                    text(", ")
                        .size(15.0)
                        .font(theme::FONT_BOLD)
                        .color(palette.ink)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                );
            }

            if let Some(target) = creator.browse.as_ref() {
                links_row = links_row.push(
                    button(
                        text(creator.text.as_str())
                            .size(15.0)
                            .font(theme::FONT_BOLD)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    )
                    .padding([1.0_f32, 0.0_f32])
                    .style(creator_link_style(palette))
                    .on_press(UiMessage::OpenBrowse(target.clone())),
                );
            } else {
                links_row = links_row.push(
                    text(creator.text.as_str())
                        .size(15.0)
                        .font(theme::FONT_BOLD)
                        .color(palette.ink)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                );
            }
        }
        by_row = by_row.push(links_row);
    }

    let meta_detail = if !facts_text.is_empty() {
        Some(facts_text)
    } else {
        subtitle_fallback.map(str::to_owned)
    };

    if let Some(meta) = meta_detail {
        by_row = by_row.push(
            text(meta)
                .size(14.0)
                .color(palette.ink.scale_alpha(0.78))
                .shaping(text::Shaping::Auto),
        );
    }

    Some(by_row.wrap().vertical_spacing(4.0).into())
}

fn creator_link_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => p.ink.scale_alpha(0.78),
            _ => p.ink,
        },
        border: Border::default(),
        ..button::Style::default()
    }
}

fn big_icon_button<'a>(
    icon: Element<'a, UiMessage>,
    active: bool,
    palette: Palette,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(BIG_ICON_SIZE))
        .height(Length::Fixed(BIG_ICON_SIZE))
        .padding(Padding::ZERO)
        .on_press_maybe(on_press)
        .style(move |_theme: &Theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            };
            let rest_color = if active { palette.accent } else { palette.ink2 };
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: rest_color,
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
        })
        .into()
}

fn build_download_action_control<'a>(
    progress: CollectionDownloadProgress,
    palette: Palette,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    match progress.state {
        CollectionDownloadState::Downloading => button(
            row![
                icons::download(16.0, palette.accent),
                text(format!("{}%", progress.percent.min(100)))
                    .size(13.0)
                    .font(theme::FONT_SEMIBOLD)
                    .color(palette.accent)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .height(Length::Fill),
        )
        .height(Length::Fixed(38.0))
        .padding([0.0_f32, 14.0_f32])
        .style(move |_theme: &Theme, status| {
            let alpha = match status {
                button::Status::Hovered => 0.22,
                button::Status::Pressed => 0.28,
                _ => 0.14,
            };
            button::Style {
                background: Some(Background::Color(palette.accent.scale_alpha(alpha))),
                text_color: palette.accent,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 19.0.into(),
                },
                ..button::Style::default()
            }
        })
        .on_press(on_press)
        .into(),
        CollectionDownloadState::Done => big_icon_button(
            icons::check_circle(22.0, palette.accent).into(),
            true,
            palette,
            Some(on_press),
        ),
        CollectionDownloadState::Partial => big_icon_button(
            icons::circle_arrow_down(22.0, palette.accent).into(),
            true,
            palette,
            Some(on_press),
        ),
        CollectionDownloadState::None => big_icon_button(
            icons::circle_arrow_down(22.0, palette.ink2).into(),
            false,
            palette,
            Some(on_press),
        ),
    }
}

// ---------------------------------------------------------------------------
// Inline Borderless Filter Pill (`height: 38px`, `10px` radius, `ink @ 0.09`, zero border)
// ---------------------------------------------------------------------------

fn build_inline_filter_pill(filter: &str, width: f32, palette: Palette) -> Element<'_, UiMessage> {
    let has_filter = !filter.is_empty();

    let mut search_row = Row::new()
        .spacing(8.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(icons::search(
            15.0,
            if has_filter {
                palette.ink
            } else {
                palette.ink3
            },
        ))
        .push(
            text_input("Filter these tracks", filter)
                .id(COLLECTION_FILTER_INPUT_ID)
                .padding([8.0_f32, 2.0_f32])
                .size(14.0)
                .width(Length::Fill)
                .style(filter_input_style(palette))
                .on_input(UiMessage::CollectionFilterChanged),
        );

    if has_filter {
        let clear_btn = button(
            container(icons::close(13.0, palette.ink2))
                .center_x(Length::Fixed(24.0))
                .center_y(Length::Fixed(24.0)),
        )
        .width(Length::Fixed(24.0))
        .height(Length::Fixed(24.0))
        .padding(Padding::ZERO)
        .style(theme::ghost_button_style(palette))
        .on_press(UiMessage::CollectionFilterChanged(String::new()));

        search_row = search_row.push(clear_btn);
    }

    let field_fill = palette
        .ink
        .scale_alpha(if has_filter { 0.13 } else { 0.09 });

    container(search_row)
        .width(Length::Fixed(width))
        .height(Length::Fixed(FILTER_FIELD_HEIGHT))
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 0.0,
            left: 12.0,
        })
        .style(move |_theme| container::Style {
            background: Some(Background::Color(field_fill)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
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
        .spacing(0.0);

    rows = rows.push(track_table_header(
        config,
        palette,
        UiMessage::CollectionSortClicked,
    ));
    rows = rows.push(Space::new().height(Length::Fixed(4.0)));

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
        "Loading more tracks…"
    } else {
        "Load more"
    };

    let mut inner = Row::new()
        .spacing(7.0)
        .height(Length::Fill)
        .align_y(Vertical::Center);
    if !loading_more {
        inner = inner.push(icons::chevron_down(14.0, palette.ink));
    }
    inner = inner.push(
        text(label)
            .size(14.0)
            .font(theme::FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None),
    );

    let btn = button(inner)
        .height(Length::Fixed(38.0))
        .padding([0.0_f32, 20.0_f32])
        .style(theme::secondary_button_style(palette))
        .on_press_maybe((!loading_more).then_some(UiMessage::LoadMorePage));

    container(btn)
        .width(Length::Fill)
        .padding(Padding {
            top: 12.0,
            right: 0.0,
            bottom: 4.0,
            left: 0.0,
        })
        .align_x(Horizontal::Center)
        .into()
}

fn empty_filter_results<'a>(filter: &str, palette: Palette) -> Element<'a, UiMessage> {
    let subtitle = format!("No track matches “{}”.", filter.trim());

    let clear_btn = button(
        container(
            text("Clear filter")
                .size(13.5)
                .font(theme::FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0_f32, 18.0_f32])
    .style(theme::secondary_button_style(palette))
    .on_press(UiMessage::CollectionFilterChanged(String::new()));

    let body = column![
        text(subtitle)
            .size(14.5)
            .color(palette.ink2)
            .wrapping(text::Wrapping::WordOrGlyph),
        clear_btn,
    ]
    .spacing(12.0)
    .align_x(Alignment::Start);

    container(body)
        .width(Length::Fill)
        .padding([24.0_f32, 0.0_f32])
        .into()
}

fn empty_tracks_placeholder<'a>(
    kind: ItemKind,
    editable: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let copy = if editable {
        "There is nothing in here yet. Right click any track and choose Add to playlist."
    } else if kind == ItemKind::Podcast {
        "No episodes here yet."
    } else {
        "No tracks here yet."
    };

    container(
        text(copy)
            .size(14.5)
            .color(palette.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .padding([24.0_f32, 0.0_f32])
    .into()
}

// ---------------------------------------------------------------------------
// Extra Related / More-by-Artist Card Sections (`Sections.vue` parity)
// ---------------------------------------------------------------------------

fn build_extra_section<'a>(
    state: &'a UiState,
    section: &'a Section,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new().spacing(12.0).width(Length::Fill);

    let (title, strap) = calm_section_title_and_strap(section);
    let on_more = section
        .more
        .as_ref()
        .map(|target| UiMessage::OpenBrowse(target.clone()));

    if title.is_some() || strap.is_some() || on_more.is_some() {
        col = col.push(shelf_header(
            title.unwrap_or_else(|| "More like this".to_owned()),
            strap,
            Some("Show all"),
            on_more,
            palette,
        ));
    }

    if section.layout == SectionLayout::Message
        && let Some(msg) = section.text.as_deref().filter(|t| !t.trim().is_empty())
    {
        let note = container(
            text(msg)
                .size(15.0)
                .line_height(1.6_f32)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .max_width(700.0);
        col = col.push(note);
    }

    if !section.items.is_empty() {
        let wide = is_wide_video_items(&section.items);
        col = col.push(render_cards_shelf_items(
            state,
            &section.items,
            wide,
            palette,
        ));
    }

    col.into()
}

// ---------------------------------------------------------------------------
// Loading & Error States
// ---------------------------------------------------------------------------

fn loading_view<'a>(pad_x: f32, palette: Palette) -> Element<'a, UiMessage> {
    let cover_ph = skeleton_block(
        Length::Fixed(220.0),
        220.0,
        14.0,
        palette.ink.scale_alpha(0.09),
    );

    let actions_ph = row![
        skeleton_block(
            Length::Fixed(PLAY_DISC_SIZE),
            PLAY_DISC_SIZE,
            PLAY_DISC_SIZE * 0.5,
            palette.ink.scale_alpha(0.12)
        ),
        skeleton_block(
            Length::Fixed(BIG_ICON_SIZE),
            BIG_ICON_SIZE,
            BIG_ICON_SIZE * 0.5,
            palette.ink.scale_alpha(0.08)
        ),
        skeleton_block(
            Length::Fixed(BIG_ICON_SIZE),
            BIG_ICON_SIZE,
            BIG_ICON_SIZE * 0.5,
            palette.ink.scale_alpha(0.08)
        ),
        skeleton_block(
            Length::Fixed(BIG_ICON_SIZE),
            BIG_ICON_SIZE,
            BIG_ICON_SIZE * 0.5,
            palette.ink.scale_alpha(0.08)
        ),
    ]
    .spacing(10.0)
    .align_y(Vertical::Center);

    let info_ph = column![
        skeleton_block(
            Length::Fixed(72.0),
            12.0,
            5.0,
            palette.ink.scale_alpha(0.08)
        ),
        skeleton_block(
            Length::Fixed(300.0),
            44.0,
            8.0,
            palette.ink.scale_alpha(0.12)
        ),
        skeleton_block(
            Length::Fixed(190.0),
            14.0,
            6.0,
            palette.ink.scale_alpha(0.08)
        ),
    ]
    .spacing(12.0)
    .width(Length::Fill);

    let header_ph = container(
        row![cover_ph, info_ph]
            .spacing(28.0)
            .align_y(Vertical::Bottom)
            .width(Length::Fill),
    )
    .padding(Padding {
        top: 44.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    let body = column![header_ph, actions_ph, skeleton_rows(10, palette)]
        .spacing(24.0)
        .width(Length::Fill);

    wrap_in_page_scroll(body.into(), pad_x, palette)
}

fn full_error_view(error: &str, palette: Palette) -> Element<'_, UiMessage> {
    let retry_btn = button(
        row![
            icons::refresh(14.0, palette.on_accent),
            text("Retry")
                .size(13.5)
                .font(theme::FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Vertical::Center),
    )
    .padding([9.0_f32, 20.0_f32])
    .style(theme::accent_button_style(palette))
    .on_press(UiMessage::RefreshPage)
    .into();

    empty_state(
        icons::alert(26.0, palette.danger),
        "Couldn't load this collection",
        error,
        Some(retry_btn),
        palette,
    )
}

fn inline_retry_banner(error: &str, palette: Palette) -> Element<'_, UiMessage> {
    let bg_alpha = if palette.dark { 0.14 } else { 0.09 };

    let retry_btn = button(
        row![
            icons::refresh(13.0, palette.ink),
            text("Retry")
                .size(13.0)
                .font(theme::FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Vertical::Center),
    )
    .padding([7.0_f32, 14.0_f32])
    .style(theme::secondary_button_style(palette))
    .on_press(UiMessage::RefreshPage);

    let banner_row = row![
        icons::alert(16.0, palette.danger),
        text(error)
            .size(13.5)
            .color(palette.ink)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
        retry_btn,
    ]
    .spacing(12.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(banner_row)
        .width(Length::Fill)
        .padding([12.0_f32, 16.0_f32])
        .style(move |_theme| container::Style {
            background: Some(Background::Color(palette.danger.scale_alpha(bg_alpha))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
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
                .font(theme::FONT_MEDIUM)
                .color(palette.ink2),
        ]
        .spacing(8.0)
        .align_y(Vertical::Center),
    )
    .padding([6.0_f32, 12.0_f32])
    .style(move |_theme| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.07))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

// ---------------------------------------------------------------------------
// Pure Helpers & Widget Styles
// ---------------------------------------------------------------------------

fn wrap_in_page_scroll(
    body: Element<'_, UiMessage>,
    pad_x: f32,
    palette: Palette,
) -> Element<'_, UiMessage> {
    let padded = container(body).width(Length::Fill).padding(Padding {
        top: 0.0,
        right: pad_x,
        bottom: PAGE_PAD_BOTTOM,
        left: pad_x,
    });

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

fn truncate_description(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if max_chars == 0 || trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut cut = trimmed.len();
    for (count, (idx, _)) in trimmed.char_indices().enumerate() {
        if count == max_chars {
            cut = idx;
            break;
        }
    }
    let slice = &trimmed[..cut];
    let clean = slice
        .rfind(char::is_whitespace)
        .filter(|&pos| pos >= cut / 2)
        .unwrap_or(cut);
    let mut out = trimmed[..clean].trim_end().to_owned();
    out.push('…');
    out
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

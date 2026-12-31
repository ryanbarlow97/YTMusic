//! Album, playlist, and podcast collection detail view for `ytmusic-ui`.
//!
//! Mirrors Electron's `CollectionView.vue`, `CollectionHeader.vue`, and
//! `PageFrame.vue`: responsive `clamp(150px, 24cqw, 264px)` 14px-rounded cover
//! with float shadow, dramatic adaptive ExtraBold `FitTitle`, inline `.by`
//! creator links and facts, 58px accent play disc + 46px circular icon actions +
//! a filter on the right (`height: 38px`, `10px` radius, `ink @ 0.09`,
//! zero border), unified sortable `TrackTable`, continuation pagination,
//! related shelves (`52px` top margin), and generous `132px` bottom clearance.

use std::sync::Arc;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, opaque, row, scrollable, space, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Size, Theme, Vector,
    border,
};
use std::borrow::Cow;
use ytmusic_core::{
    BrowseTarget, CollectionDownloadProgress, CollectionDownloadState, Header, Item, ItemKind,
    LikeStatus, Link, Page, PlaybackState, Route, Section, SectionLayout, best_thumbnail,
    collection_progress, fold_search, kind_of_browse, normalize_playlist_id,
};

use crate::icons;
use crate::menus::MenuAbout;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::views::home_browse::{
    calm_section_title_and_strap, inner_pane_width, is_wide_video_items, main_pane_width,
    page_pad_x, render_cards_shelf_items, render_tracks_section, shelf_header,
};
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::clamped::{Set, clamped};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::{flat_play_disc, icon_button, play_disc_button};
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::media::{chips_bar, cover, empty_state, fit_title};
use crate::widgets::page_scroll::HEAD_ID;
use crate::widgets::sleeve::{Blank, large_sleeve};
use crate::widgets::tip::tip;
use crate::widgets::track_table::{
    TrackRowCallbacks, TrackRowState, TrackTableConfig, skeleton_table, sort_track_indices,
    track_table,
};

/// Stable widget ID for focusing the collection's local track filter input.
pub const COLLECTION_FILTER_INPUT_ID: &str = "ytmusic-collection-filter-input";

pub(crate) const FILTER_FIELD_HEIGHT: f32 = 38.0;
const BIG_ICON_SIZE: f32 = 46.0;
const PLAY_DISC_SIZE: f32 = 58.0;
const PAGE_PAD_BOTTOM: f32 = 132.0;

/// Renders the Album, Playlist, or Podcast collection detail view for `browse_id`.
pub fn collection_view<'a>(state: &'a UiState, browse_id: &'a str) -> Element<'a, UiMessage> {
    let palette = state.palette;

    if state.page_loading && state.current_page.is_none() {
        return loading_view(state, browse_id);
    }

    if let Some(error) = state.page_error.as_deref()
        && state.current_page.is_none()
    {
        return full_error_view(error, palette);
    }

    let Some(page) = state.current_page.as_ref() else {
        let retry_btn = button(
            row![
                icons::ARROW_CLOCKWISE.bold().at(14.0, palette.on_accent),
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
            icons::VINYL_RECORD.at(28.0, palette.ink3),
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

    let (list, extra_sections) = partition_sections(&page.sections);
    let tracks: &'a [Item] = list.map_or(&[], |list| &list.items);
    let all_track_refs: Vec<&'a Item> = tracks.iter().collect();

    if header.is_none() && all_track_refs.is_empty() && extra_sections.is_empty() {
        let retry_btn = button(
            row![
                icons::ARROW_CLOCKWISE.bold().at(14.0, palette.on_accent),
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
            icons::VINYL_RECORD.at(28.0, palette.ink3),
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

    // Precompute filtered/sorted track indices.
    let context_items: Arc<[Item]> = tracks.into();
    let indices = sort_track_indices(
        tracks,
        state.collection.sort,
        state.collection.dir,
        &state.collection.filter,
    );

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
    }

    // 1. CollectionHeader (hero cover + metadata + actions bar with the filter)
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
    let has_continuation = list.map_or(&page.continuation, |list| &list.continuation);
    let has_continuation = has_continuation.is_some();

    if !all_track_refs.is_empty() {
        let fitting =
            TrackTableConfig::fitting(all_track_refs.iter().copied(), inner_pane_width(state));
        let table_config = TrackTableConfig {
            show_cover: kind != ItemKind::Album,
            show_album: kind != ItemKind::Album && fitting.show_album,
            sortable: true,
            sort: state.collection.sort,
            dir: state.collection.dir,
            ..fitting
        };

        let playlist_id_owned = header_playlist_id.map(str::to_owned);
        let mut tracks_col = Column::new().spacing(12.0).width(Length::Fill);

        if indices.is_empty() {
            tracks_col = tracks_col.push(empty_filter_results(&state.collection.filter, palette));
        } else {
            let play_context = context_items;
            let play_pid = playlist_id_owned;

            let callbacks = TrackRowCallbacks::new(
                move |_idx, item| {
                    state.click_on_song(item, || {
                        track_play_message(state, item, &play_context, play_pid.as_deref())
                    })
                },
                move |_idx, item| track_like_message(state, item),
                |target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()),
                |target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()),
                |_idx, item| UiMessage::OpenMenu(MenuAbout::Item(item.clone())),
                UiMessage::CollectionSortClicked,
            );

            tracks_col = tracks_col.push(track_table(
                tracks,
                Some(&indices),
                table_config,
                &state.images,
                palette,
                move |_idx, item| TrackRowState {
                    hides_artists: is_by(header, kind, item),
                    ..TrackRowState::of(state, item)
                },
                callbacks,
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
        if extra_sections.is_empty() || list.is_some() {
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
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let pane_w = main_pane_width(state);

    let kind_label = header
        .and_then(type_in_words)
        .unwrap_or_else(|| collection_kind_label(kind));
    let title = header
        .map(|h| h.title.as_str())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(kind_label);

    let cover_url = header
        .and_then(|h| best_thumbnail(&h.thumbs, 400))
        .or_else(|| tracks.first().and_then(|t| best_thumbnail(&t.thumbs, 400)));

    let cover_art = hero_cover(state, cover_url, Blank::on(palette));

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
        let about = about(state, desc);
        words = words.push(container(about).padding(Padding::ZERO.top(14.0)));
    }

    if let Some(by_row) = build_by_metadata_row(state, header, palette) {
        words = words.push(container(by_row).width(Length::Fill).padding(Padding {
            top: 14.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    let hero = hero(state, cover_art, words.into());

    // Actions bar (`padding: 26px 0 20px; gap: 10px`) + the filter on the right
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
            container(tip(
                play_disc_button(is_playing, PLAY_DISC_SIZE, palette, on_play),
                if is_playing { "Pause" } else { "Play" },
                palette,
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
        action_row = action_row.push(tip(
            big_icon_button(
                icons::SHUFFLE.bold().at(26.0, palette.ink2).into(),
                false,
                palette,
                Some(UiMessage::PlayCollection { shuffle: true }),
            ),
            "Shuffle",
            palette,
        ));
    }

    if let Some(h) = header
        && let Some(saved) = h.saved
        && !h.editable
    {
        let color = if saved { palette.accent } else { palette.ink2 };
        let icon = icons::BOOKMARK_SIMPLE.fill_if(saved).at(26.0, color);
        action_row = action_row.push(tip(
            big_icon_button(
                icon.into(),
                saved,
                palette,
                Some(UiMessage::ToggleSaveCollection),
            ),
            if saved {
                "Remove from library"
            } else {
                "Save to library"
            },
            palette,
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

    if let Some(h) = header {
        action_row = action_row.push(tip(
            big_icon_button(
                icons::DOTS_THREE.bold().at(30.0, palette.ink2).into(),
                false,
                palette,
                Some(UiMessage::OpenMenu(MenuAbout::OpenList(
                    collection_header_item(h, browse_id, kind),
                ))),
            ),
            "More",
            palette,
        ));
    }

    if has_track_list {
        let filter = (!state.collection.is_away).then(|| track_filter(state, palette));
        action_row = action_row.push(space::horizontal()).push(filter);
    }

    let actions_bar = container(action_row)
        .id(HEAD_ID)
        .width(Length::Fill)
        .padding(Padding {
            top: 26.0,
            right: 0.0,
            bottom: 20.0,
            left: 0.0,
        });

    column![hero, actions_bar]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

/// On top of each other in a narrow pane.
fn is_stacked(state: &UiState) -> bool {
    main_pane_width(state) <= 560.0
}

fn hero_cover_size(state: &UiState) -> f32 {
    if is_stacked(state) {
        180.0
    } else {
        (main_pane_width(state) * 0.24).clamp(150.0, 264.0).round()
    }
}

/// Shows the picture that was clicked until its own is there.
fn hero_cover<'a>(state: &UiState, url: Option<&str>, blank: Blank) -> Element<'a, UiMessage> {
    const RADIUS: f32 = 14.0;
    let dark = state.palette.dark;
    let size = hero_cover_size(state);
    let shown = url.is_some() || state.page_cover.is_some();
    let sleeve = large_sleeve(
        url.or(state.page_cover.as_deref()),
        state.page_cover.as_deref(),
        Size::new(size, size),
        RADIUS.into(),
        &state.images,
        blank,
    );
    container(sleeve)
        .style(move |_theme: &Theme| container::Style {
            border: Border {
                radius: RADIUS.into(),
                ..Border::default()
            },
            shadow: if shown {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, if dark { 0.48 } else { 0.20 }),
                    offset: Vector::new(0.0, 14.0),
                    blur_radius: 38.0,
                }
            } else {
                Shadow::default()
            },
            ..container::Style::default()
        })
        .into()
}

fn hero<'a>(
    state: &UiState,
    cover: Element<'a, UiMessage>,
    words: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let both: Element<'a, UiMessage> = if is_stacked(state) {
        column![cover, words]
            .spacing(20.0)
            .width(Length::Fill)
            .into()
    } else {
        // The words end where the cover does. Longer ones go on below it, and it stays where it is.
        let words = row![words, space().height(hero_cover_size(state))].align_y(Vertical::Bottom);
        row![cover, words]
            .spacing((main_pane_width(state) * 0.03).clamp(20.0, 32.0).round())
            .width(Length::Fill)
            .into()
    };
    container(both)
        .width(Length::Fill)
        .padding(Padding {
            top: 44.0,
            ..Padding::ZERO
        })
        .into()
}

fn build_by_metadata_row<'a>(
    state: &'a UiState,
    header: Option<&'a Header>,
    palette: Palette,
) -> Option<Element<'a, UiMessage>> {
    let header = header?;

    let facts_text = year_of(header)
        .into_iter()
        .chain(header.facts.iter().map(String::as_str))
        .map(str::trim)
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
                let open = UiMessage::OpenBrowse(target.clone());
                let hint = open.hint();
                let link = button(
                    text(creator.text.as_str())
                        .size(15.0)
                        .font(theme::FONT_BOLD)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                )
                .padding([1.0_f32, 0.0_f32])
                .style(creator_link_style(palette))
                .on_press(open);
                links_row = links_row.push(ahead(link, hint));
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
                icons::DOWNLOAD_SIMPLE.at(16.0, palette.accent),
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
            icons::ARROW_CIRCLE_DOWN
                .fill()
                .at(26.0, palette.accent)
                .into(),
            true,
            palette,
            Some(on_press),
        ),
        CollectionDownloadState::Partial => big_icon_button(
            icons::ARROW_CIRCLE_DOWN.at(26.0, palette.accent).into(),
            true,
            palette,
            Some(on_press),
        ),
        CollectionDownloadState::None => big_icon_button(
            icons::ARROW_CIRCLE_DOWN.at(26.0, palette.ink2).into(),
            false,
            palette,
            Some(on_press),
        ),
    }
}

/// Two lines of the description, and all of it after a click.
fn about<'a>(state: &'a UiState, words: &'a str) -> Element<'a, UiMessage> {
    const SIZE: f32 = 14.0;
    const LEADING: f32 = 1.45;
    let palette = state.palette;
    let (rest, lit) = (palette.ink.scale_alpha(0.74), palette.ink);
    let gap = (main_pane_width(state) * 0.03).clamp(20.0, 32.0).round();
    let beside = if is_stacked(state) {
        0.0
    } else {
        hero_cover_size(state) + gap
    };
    let width = (inner_pane_width(state) - beside).clamp(120.0, 680.0);
    let set = Set {
        width,
        size: SIZE,
        line_height: LEADING,
        font: theme::FONT_REGULAR,
    };
    let is_open = state.collection.about_open;
    let start = clamped(words, set, 2);
    let is_long = start.is_some();
    let shown = match start.filter(|_| !is_open) {
        Some(start) => Cow::Owned(start),
        None => Cow::Borrowed(words),
    };
    let shown = text(shown)
        .size(SIZE)
        .line_height(LEADING)
        .shaping(text::Shaping::Advanced)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(width);
    if !is_long {
        return shown.color(rest).into();
    }
    let shown: Element<'a, UiMessage> = if is_open {
        let most = (state.viewport_h * 0.4).max(120.0);
        let long = scrollable(shown)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(4.0)
                    .scroller_width(4.0)
                    .spacing(6.0),
            ))
            .style(theme::subtle_scrollable_style(palette));
        container(long).max_height(most).into()
    } else {
        shown.into()
    };
    button(shown)
        .padding(0.0)
        .style(move |_: &Theme, status| button::Style {
            text_color: match status {
                button::Status::Hovered | button::Status::Pressed => lit,
                _ => rest,
            },
            ..button::Style::default()
        })
        .on_press(UiMessage::CollectionAbout(!is_open))
        .into()
}

/// Stays at the top of a long list, with what its header has.
pub(crate) fn bar(state: &UiState) -> Option<Element<'_, UiMessage>> {
    let Route::Browse { target } = &state.route else {
        return None;
    };
    let palette = state.palette;
    let page = state.current_page.as_ref()?;
    let header = page.header.as_ref()?;
    let (list, _) = partition_sections(&page.sections);
    let songs: Vec<&Item> = list.map_or(&[][..], |list| &list.items).iter().collect();
    let list_id = header.playlist_id.as_deref();
    let is_playing =
        state.is_playing() && is_collection_current(state, &target.id, list_id, &songs);
    let play = if is_playing {
        UiMessage::TogglePlayPause
    } else {
        UiMessage::PlayCollection { shuffle: false }
    };
    let title = clip_text(header.title.trim())
        .size(19.0)
        .font(theme::FONT_HEADING)
        .color(palette.ink);
    let filter = (!songs.is_empty()).then(|| track_filter(state, palette));
    let parts = row![
        flat_play_disc(is_playing, 42.0, palette, play),
        container(title).width(Length::Fill).clip(true),
        filter,
    ]
    .spacing(14.0)
    .align_y(Vertical::Center);
    let glass = Frost::new(palette, 0.0)
        .tint(palette.ground, 0.7)
        .blur(40.0, 1.8)
        .flat();
    let bar = container(parts)
        .width(Length::Fill)
        .height(64.0)
        .align_y(Vertical::Center)
        .padding([0.0, page_pad_x(state)]);
    Some(opaque(frosted(glass, bar)))
}

/// A button that turns into a field, as in Electron.
fn track_filter(state: &UiState, palette: Palette) -> Element<'_, UiMessage> {
    let filter = state.collection.filter.as_str();
    if !state.collection.filtering && filter.is_empty() {
        return tip(
            icon_button(
                icons::MAGNIFYING_GLASS.at(20.0, palette.ink2).into(),
                36.0,
                false,
                palette,
                Some(UiMessage::CollectionFilterOpened(true)),
            ),
            "Filter these tracks",
            palette,
        );
    }
    let field = text_input("Filter these tracks", filter)
        .id(COLLECTION_FILTER_INPUT_ID)
        .padding(0.0)
        .size(14.0)
        .style(filter_input_style(palette))
        .on_input(UiMessage::CollectionFilterChanged);
    container(field)
        .width((main_pane_width(state) * 0.42).min(220.0))
        .height(FILTER_FIELD_HEIGHT)
        .align_y(Vertical::Center)
        .padding([0.0, 14.0])
        .style(move |_theme| container::Style {
            background: Some(palette.ink.scale_alpha(0.09).into()),
            border: border::rounded(10.0),
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Multi-Section Track Table Fallback & Continuation
// ---------------------------------------------------------------------------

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
        inner = inner.push(icons::CARET_DOWN.at(14.0, palette.ink));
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
    if section.layout == SectionLayout::Tracks {
        return render_tracks_section(state, section, palette);
    }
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

/// Everything is where it will be once the page is there.
fn loading_view<'a>(state: &'a UiState, browse_id: &str) -> Element<'a, UiMessage> {
    let faint = state.skeleton_palette();
    let block = |width: f32, height: f32, radius: f32, alpha: f32| {
        skeleton_block(
            Length::Fixed(width),
            height,
            radius,
            faint.ink.scale_alpha(alpha),
        )
    };
    let round = |size: f32, alpha: f32| block(size, size, size / 2.0, alpha);

    let words = column![
        block(300.0, 58.0, 8.0, 0.10),
        container(block(190.0, 14.0, 4.0, 0.08))
            .height(Length::Fixed(28.0))
            .align_y(Vertical::Center),
    ]
    .spacing(14.0)
    .width(Length::Fill);
    let actions = container(
        row![
            container(round(PLAY_DISC_SIZE, 0.10)).padding(Padding {
                right: 10.0,
                ..Padding::ZERO
            }),
            round(BIG_ICON_SIZE, 0.07),
            round(BIG_ICON_SIZE, 0.07),
            round(BIG_ICON_SIZE, 0.07),
            round(BIG_ICON_SIZE, 0.07),
        ]
        .spacing(10.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding {
        top: 26.0,
        bottom: 20.0,
        ..Padding::ZERO
    });
    let with_covers = resolve_collection_kind(None, browse_id) != ItemKind::Album;

    let body = column![
        hero(
            state,
            hero_cover(state, None, Blank::on(faint)),
            words.into()
        ),
        actions,
        skeleton_table(10, with_covers, faint)
    ]
    .width(Length::Fill);
    wrap_in_page_scroll(body.into(), page_pad_x(state), state.palette)
}

fn full_error_view(error: &str, palette: Palette) -> Element<'_, UiMessage> {
    let retry_btn = button(
        row![
            icons::ARROW_CLOCKWISE.bold().at(14.0, palette.on_accent),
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
        icons::WARNING_CIRCLE.fill().at(26.0, palette.danger),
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
            icons::ARROW_CLOCKWISE.bold().at(13.0, palette.ink),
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
        icons::WARNING_CIRCLE.fill().at(16.0, palette.danger),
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

pub(crate) fn filter_input_style(
    p: Palette,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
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

/// The songs of the collection, and what else is on its page.
fn partition_sections(sections: &[Section]) -> (Option<&Section>, Vec<&Section>) {
    let list = sections
        .iter()
        .position(|section| section.layout == SectionLayout::Tracks);
    let others = sections
        .iter()
        .enumerate()
        .filter(|(place, _)| Some(*place) != list)
        .map(|(_, section)| section)
        .filter(|section| {
            let has_text = |text: &str| !text.trim().is_empty();
            !section.items.is_empty() || section.text.as_deref().is_some_and(has_text)
        });
    (list.map(|list| &sections[list]), others.collect())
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

/// The parts of what YouTube says about it, such as "EP" and "2019".
fn said_of(header: &Header) -> impl Iterator<Item = &str> {
    let said = header.subtitle.as_deref().unwrap_or_default();
    said.split('•').map(str::trim)
}

fn type_in_words(header: &Header) -> Option<&str> {
    const TYPES: [&str; 7] = [
        "Album",
        "Single",
        "EP",
        "Audiobook",
        "Playlist",
        "Podcast",
        "Chart",
    ];
    said_of(header).find(|word| TYPES.iter().any(|kind| kind.eq_ignore_ascii_case(word)))
}

fn year_of(header: &Header) -> Option<&str> {
    let is_digit = |letter: u8| letter.is_ascii_digit();
    let year = said_of(header).find(|word| word.len() == 4 && word.bytes().all(is_digit))?;
    let is_said = header.facts.iter().any(|fact| fact.trim() == year);
    (!is_said).then_some(year)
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
        colour: None,
    }
}

/// Whether it is by whom the whole album is, which its header says already.
fn is_by(header: Option<&Header>, kind: ItemKind, item: &Item) -> bool {
    let Some(header) = header.filter(|_| kind == ItemKind::Album) else {
        return false;
    };
    let names = |links: &[Link]| -> Vec<String> {
        let names = links.iter().map(|link| fold_search(&link.text));
        names.filter(|name| !name.is_empty()).collect()
    };
    names(&header.by) == names(&item.artists)
}

fn track_play_message(
    state: &UiState,
    item: &Item,
    context_items: &Arc<[Item]>,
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
        context_items: Arc::clone(context_items),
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
            colour: None,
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
            colour: None,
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
        let ctx: Arc<[Item]> = [t1.clone(), t2.clone()].into();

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
                    owners: Some(bid.to_owned()).into_iter().collect(),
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

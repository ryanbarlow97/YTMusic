//! Search view for `ytmusic-ui`.
//!
//! Mirrors Electron's `SearchView.vue` and `PageFrame.vue`:
//! - Prepended `"Everything"` filter chip alongside search filter chips (`margin-bottom: 26px`)
//! - Always-dark 18px-radius Top Result spotlight card paired side-by-side with
//!   the top 6 `"Songs"` table (2fr / 3fr split above `760px`, `44px` bottom gap)
//! - Grouped horizontal shelves in Electron's exact order: Artists, Albums,
//!   Videos (16:9 wide), Playlists, and Podcasts and episodes (`46px` rhythm)
//! - Filtered mode rendering either a full-width `TrackTable` (Songs/Videos/Episodes)
//!   or a responsive wrapping card grid (Artists/Albums/Playlists/Podcasts)
//! - Generous `132px` bottom clearance above `PlayerDock`.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use iced::alignment::{self, Vertical};
use iced::widget::{
    Column, Row, button, container, image, mouse_area, row, scrollable, space, stack, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Gradient, Length, Padding, Radians,
    Shadow, Theme, Vector, gradient,
};
use ytmusic_core::{
    BrowseTarget, Chip, Item, ItemKind, LikeStatus, Page, Route, Section, SectionLayout,
    best_thumbnail,
};

use crate::glow::Made;
use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{
    self, FONT_BOLD, FONT_HEADING, FONT_MEDIUM, FONT_SEMIBOLD, Palette, oklch_to_color,
};
use crate::views::home_browse::{
    ROW_REACH, inner_pane_width, is_item_current, is_wide_video_item_refs, item_video_id,
    main_pane_width, open_message_for_item, page_pad_x, page_title, play_action_for_item,
    reach_out, render_cards_grid_refs, render_cards_shelf, shelf_header,
};
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::drag::draggable;
use crate::widgets::fit_title::{fit_title, fitted_height};
use crate::widgets::media::{cover, empty_state, skeleton_cards, skeleton_rows};
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::track_table::{
    TRACK_ROW_HEIGHT, TrackRowActions, TrackRowState, TrackTableConfig, track_row, track_rows,
    want_covers,
};

const PAGE_PAD_TOP: f32 = 24.0;
const PAGE_PAD_BOTTOM: f32 = 132.0;
const MAX_HISTORY_CHIP_CHARS: usize = 42;
const MAX_BEST_SONGS: usize = 6;
const BEST_HEADING_HEIGHT: f32 = 36.0;

/// Renders the Search page for the active `query`.
///
/// - When `query.trim().is_empty()`, shows the `"Search"` heading, clickable
///   recent search history pills (with per-item removal and `"Clear"`), and the
///   Search empty state.
/// - When offline with no cached page, shows an offline banner linking straight
///   to Downloads.
/// - When a search [`Page`] is loaded, renders the `"Everything"` + category
///   filter chips, either the filtered `TrackTable`/`Grid` or the unfiltered
///   Top Result spotlight + Songs 2-column hero and grouped Artists / Albums /
///   Videos / Playlists / Podcasts shelves, plus `"Load more"` pagination.
pub fn search_view<'a>(state: &'a UiState, query: &'a str) -> Element<'a, UiMessage> {
    let p = state.palette;
    let pad_x = page_pad_x(state);
    let trimmed = query.trim();
    let offline = state.config.downloads.offline_mode;

    let mut content: Column<'a, UiMessage> = Column::new().spacing(0.0).width(Length::Fill);

    if trimmed.is_empty() {
        let mut landing = Column::new().spacing(24.0).width(Length::Fill);
        landing = landing.push(page_title(state, "Search"));

        if offline {
            landing = landing.push(offline_compact_banner(
                "Offline mode is active — search needs an internet connection.",
                p,
            ));
        }

        let history_terms: Vec<&'a str> = state
            .search
            .history
            .iter()
            .map(String::as_str)
            .filter(|entry| !entry.trim().is_empty())
            .collect();

        if !history_terms.is_empty() {
            landing = landing.push(recent_history_section(&history_terms, p));
        }

        landing = landing.push(empty_state(
            icons::MAGNIFYING_GLASS.at(26.0, p.ink2),
            "Search YouTube Music",
            "Find songs, albums, artists, playlists, and podcasts.",
            None,
            p,
        ));

        content = content.push(landing);
    } else if offline && state.current_page.is_none() {
        content = content.push(offline_full_banner(p));
    } else if let Some(page) = state.current_page.as_ref() {
        let active_params = match &state.route {
            Route::Search { params, .. } => params.as_deref().filter(|s| !s.is_empty()),
            _ => None,
        };
        let is_filtered = active_params.is_some() || page.chips.iter().any(|c| c.selected);

        if offline {
            content = content.push(
                container(offline_compact_banner(
                    "Offline mode — showing cached search results.",
                    p,
                ))
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 20.0,
                    left: 0.0,
                }),
            );
        }

        if let Some(err) = state
            .page_error
            .as_deref()
            .map(str::trim)
            .filter(|msg| !msg.is_empty())
        {
            content = content.push(
                container(inline_error_banner(err, p))
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 20.0,
                        left: 0.0,
                    }),
            );
        }

        // Filter chips bar with prepended "Everything" chip (SearchView.vue: `.chips { margin-bottom: 26px }`).
        if !page.chips.is_empty() {
            content = content.push(
                container(build_search_chips_bar(
                    trimmed,
                    &page.chips,
                    !is_filtered,
                    p,
                ))
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 26.0,
                    left: 0.0,
                }),
            );
        }

        let messages: Vec<&'a Section> = page
            .sections
            .iter()
            .filter(|s| {
                s.layout == SectionLayout::Message
                    && s.text.as_deref().is_some_and(|t| !t.trim().is_empty())
            })
            .collect();

        let nothing = page.sections.iter().all(|s| s.items.is_empty()) && messages.is_empty();

        if nothing {
            if state.page_loading {
                content = content.push(search_loading_skeleton(state.skeleton_palette()));
            } else {
                content = content.push(nothing_found_block(trimmed, p));
            }
        } else if is_filtered {
            if !messages.is_empty() {
                content = content.push(
                    container(render_message_sections(&messages, p))
                        .width(Length::Fill)
                        .padding(Padding {
                            top: 0.0,
                            right: 0.0,
                            bottom: 24.0,
                            left: 0.0,
                        }),
                );
            }
            content = content.push(render_filtered_results(state, page, p));
        } else {
            if !messages.is_empty() {
                content = content.push(
                    container(render_message_sections(&messages, p))
                        .width(Length::Fill)
                        .padding(Padding {
                            top: 0.0,
                            right: 0.0,
                            bottom: 28.0,
                            left: 0.0,
                        }),
                );
            }
            content = content.push(render_everything_results(state, page, p));
        }

        if page.continuation.is_some() {
            let loading_more = state.collection.loading_more || state.page_loading;
            content = content.push(
                container(load_more_footer(loading_more, offline, p))
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 24.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    }),
            );
        }
    } else if state.page_loading {
        content = content.push(search_loading_skeleton(state.skeleton_palette()));
    } else if let Some(err) = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|msg| !msg.is_empty())
    {
        content = content.push(empty_state(
            icons::WARNING_CIRCLE.fill().at(26.0, p.danger),
            "Couldn't load search results",
            err,
            Some(retry_button(p)),
            p,
        ));
    } else {
        content = content.push(empty_state(
            icons::MAGNIFYING_GLASS.at(26.0, p.ink2),
            "No results yet",
            "Refresh to search YouTube Music for this query.",
            Some(retry_button(p)),
            p,
        ));
    }

    let body = container(content).width(Length::Fill).padding(Padding {
        top: PAGE_PAD_TOP,
        right: pad_x,
        bottom: PAGE_PAD_BOTTOM,
        left: pad_x,
    });

    scrollable(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .scroller_width(6.0)
                .margin(2.0),
        ))
        .style(theme::subtle_scrollable_style(p))
        .into()
}

// ---------------------------------------------------------------------------
// Search Filter Chips Strip (Prepends "Everything" matching SearchView.vue)
// ---------------------------------------------------------------------------

fn build_search_chips_bar<'a>(
    query: &'a str,
    chips: &'a [Chip],
    everything_selected: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut strip: Row<'a, UiMessage> = Row::with_capacity(chips.len() + 1)
        .spacing(8.0)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 2.0,
            right: 2.0,
            bottom: 6.0,
            left: 2.0,
        });

    let all_chip = button(
        container(
            text("Everything")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0_f32, 15.0_f32])
    .style(theme::pill_button_style(p, everything_selected))
    .on_press(UiMessage::Navigate(Route::Search {
        query: query.to_owned(),
        params: None,
    }));

    strip = strip.push(all_chip);

    for chip in chips {
        let pill = button(
            container(
                text(chip.text.as_str())
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0_f32, 15.0_f32])
        .style(theme::pill_button_style(p, chip.selected))
        .on_press(UiMessage::SelectChip(chip.browse.clone()));

        strip = strip.push(pill);
    }

    smooth(
        scrollable(strip)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .width(4.0)
                    .scroller_width(4.0)
                    .margin(0.0),
            ))
            .width(Length::Fill)
            .style(theme::subtle_scrollable_style(p)),
    )
}

// ---------------------------------------------------------------------------
// Unfiltered "Everything" Layout (SearchView.vue: Top Result + Songs + Grouped Shelves)
// ---------------------------------------------------------------------------

struct EverythingGroups<'a> {
    lead: Option<&'a Item>,
    songs: Vec<&'a Item>,
    shelves: Vec<GroupedShelf<'a>>,
}

struct GroupedShelf<'a> {
    title: &'static str,
    items: Vec<&'a Item>,
    more_chip: Option<&'a Chip>,
}

fn partition_everything<'a>(page: &'a Page) -> EverythingGroups<'a> {
    let top_idx = page
        .sections
        .iter()
        .position(|s| s.layout == SectionLayout::Feature && !s.items.is_empty());

    let lead = top_idx.and_then(|idx| page.sections[idx].items.first());

    let mut seen: HashSet<&'a str> = HashSet::new();
    if let Some(lead_item) = lead {
        seen.insert(lead_item.key.as_str());
    }

    let mut rest: Vec<&'a Item> = Vec::new();
    if let Some(idx) = top_idx {
        for item in page.sections[idx].items.iter().skip(1) {
            if seen.insert(item.key.as_str()) {
                rest.push(item);
            }
        }
    }
    for (idx, section) in page.sections.iter().enumerate() {
        if Some(idx) == top_idx || section.layout == SectionLayout::Message {
            continue;
        }
        for item in &section.items {
            if seen.insert(item.key.as_str()) {
                rest.push(item);
            }
        }
    }

    let songs: Vec<&'a Item> = rest
        .iter()
        .copied()
        .filter(|item| item.kind == ItemKind::Song)
        .collect();

    const GROUP_SPECS: &[(&str, &[ItemKind], &[&str])] = &[
        ("Artists", &[ItemKind::Artist], &["artists"]),
        ("Albums", &[ItemKind::Album], &["albums"]),
        ("Videos", &[ItemKind::Video], &["videos"]),
        ("Playlists", &[ItemKind::Playlist], &["playlists"]),
        (
            "Podcasts and episodes",
            &[ItemKind::Podcast, ItemKind::Episode],
            &["podcasts", "episodes"],
        ),
    ];

    let mut shelves: Vec<GroupedShelf<'a>> = Vec::new();
    for &(title, kinds, chip_needles) in GROUP_SPECS {
        let items: Vec<&'a Item> = rest
            .iter()
            .copied()
            .filter(|item| kinds.contains(&item.kind))
            .collect();
        if items.is_empty() {
            continue;
        }
        let more_chip = find_chip_matching(&page.chips, chip_needles);
        shelves.push(GroupedShelf {
            title,
            items,
            more_chip,
        });
    }

    let leftover: Vec<&'a Item> = rest
        .iter()
        .copied()
        .filter(|item| matches!(item.kind, ItemKind::Other | ItemKind::Mood))
        .collect();
    if !leftover.is_empty() {
        shelves.push(GroupedShelf {
            title: "More results",
            items: leftover,
            more_chip: None,
        });
    }

    EverythingGroups {
        lead,
        songs,
        shelves,
    }
}

fn find_chip_matching<'a>(chips: &'a [Chip], needles: &[&str]) -> Option<&'a Chip> {
    chips.iter().find(|chip| {
        let lower = chip.text.trim().to_ascii_lowercase();
        needles
            .iter()
            .any(|needle| lower.starts_with(needle) || lower.contains(needle))
    })
}

fn render_everything_results<'a>(
    state: &'a UiState,
    page: &'a Page,
    p: Palette,
) -> Element<'a, UiMessage> {
    let groups = partition_everything(page);
    let song_chip = find_chip_matching(&page.chips, &["songs"]);
    let mut blocks = Column::new().spacing(0.0).width(Length::Fill);
    let width = inner_pane_width(state);
    let beside = main_pane_width(state) > 760.0;

    // 1. `.best`: Top Result Spotlight Card + Top 6 Songs side-by-side (`margin-bottom: 44px`).
    if groups.lead.is_some() || !groups.songs.is_empty() {
        let best_section: Element<'a, UiMessage> = match (groups.lead, groups.songs.is_empty()) {
            (Some(lead), false) => {
                let shown = groups.songs.len().min(MAX_BEST_SONGS) as f32;
                let songs_height = if beside {
                    BEST_HEADING_HEIGHT + 6.0 + shown * TRACK_ROW_HEIGHT
                } else {
                    0.0
                };
                let lead_width = if beside {
                    (width - 28.0) * 2.0 / 5.0
                } else {
                    width
                };
                let lead_card = draggable(
                    build_lead_spotlight_card(state, lead, lead_width, songs_height, p),
                    lead,
                );
                let songs_width = if beside {
                    (width - 28.0) * 3.0 / 5.0
                } else {
                    width
                };
                let songs_block =
                    build_best_songs_block(state, &groups.songs, song_chip, songs_width, p);
                if beside {
                    Row::new()
                        .spacing(28.0)
                        .align_y(Vertical::Top)
                        .width(Length::Fill)
                        .push(container(lead_card).width(Length::FillPortion(2)))
                        .push(container(songs_block).width(Length::FillPortion(3)))
                        .into()
                } else {
                    Column::new()
                        .spacing(28.0)
                        .width(Length::Fill)
                        .push(lead_card)
                        .push(songs_block)
                        .into()
                }
            }
            (Some(lead), true) => container(draggable(
                build_lead_spotlight_card(state, lead, width.min(520.0), 0.0, p),
                lead,
            ))
            .width(Length::Fill)
            .max_width(520.0)
            .into(),
            (None, false) => build_best_songs_block(state, &groups.songs, song_chip, width, p),
            (None, true) => space().height(Length::Fixed(0.0)).into(),
        };

        blocks = blocks.push(
            container(best_section)
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: if groups.shelves.is_empty() { 0.0 } else { 44.0 },
                    left: 0.0,
                }),
        );
    }

    // 2. Grouped horizontal shelves (Artists, Albums, Videos, Playlists, Podcasts & episodes).
    if !groups.shelves.is_empty() {
        let mut shelf_blocks: Vec<Element<'a, UiMessage>> =
            Vec::with_capacity(groups.shelves.len());

        for shelf in groups.shelves {
            let on_more = shelf
                .more_chip
                .map(|chip| UiMessage::SelectChip(chip.browse.clone()));
            let wide = is_wide_video_item_refs(&shelf.items);
            let heading = shelf_header(shelf.title, None, Some("Show all"), on_more, p);
            let of = (shelf.title, shelf.items.first().map(|item| &item.key));
            shelf_blocks.push(render_cards_shelf(
                state,
                of,
                Some(heading),
                &shelf.items,
                wide,
                p,
            ));
        }

        blocks = blocks.push(
            Column::with_children(shelf_blocks)
                .spacing(46.0)
                .width(Length::Fill),
        );
    }

    blocks.into()
}

/// Spotlight Top Result card matching `SearchView.vue` `.lead`:
/// always dark `18px`-radius tinted gradient card (`padding: 24px`), `150×150`
/// cover (circular for Artist, `12px` radius otherwise), adaptive white ExtraBold
/// headline, kind + artist links, white `Play`/`Shuffle` primary pill + `"More"` pill.
fn build_lead_spotlight_card<'a>(
    state: &'a UiState,
    lead: &'a Item,
    width: f32,
    // As tall as the songs beside it, at least
    beside: f32,
    p: Palette,
) -> Element<'a, UiMessage> {
    let dark = Palette::forced_dark(p.seed);
    let is_artist = lead.kind == ItemKind::Artist;
    let is_current = is_item_current(state, lead);
    let is_playing = is_current && state.is_playing();

    let cover_url = best_thumbnail(&lead.thumbs, 300);
    let art_radius = if is_artist { 75.0 } else { 12.0 };
    let art = container(cover(
        cover_url,
        150.0,
        art_radius,
        is_artist,
        &state.images,
        dark,
    ))
    .width(Length::Fixed(150.0))
    .height(Length::Fixed(150.0))
    .style(move |_theme: &Theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: art_radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 32.0,
        },
        ..container::Style::default()
    });

    let room = width - 48.0;
    let title = fit_title(&lead.title, room, 112.0, 72.0, 2, Color::WHITE);
    let title_height = fitted_height(&lead.title, room, 112.0, 72.0, 2);
    let title_el = container(title).width(Length::Fill).padding(Padding {
        top: 28.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    // Subtitle: `<Kind>` + optional `by <Artist links>`
    let kind_str = search_kind_label(lead.kind);
    let mut sub_row = Row::new().spacing(0.0).align_y(Vertical::Center).push(
        text(kind_str)
            .size(15.0)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.82))
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    );

    let non_empty_artists: Vec<&ytmusic_core::Link> = lead
        .artists
        .iter()
        .filter(|a| !a.text.trim().is_empty())
        .collect();
    if !non_empty_artists.is_empty() {
        sub_row = sub_row.push(
            text(" by ")
                .size(15.0)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.82))
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
        for (idx, artist) in non_empty_artists.iter().enumerate() {
            if idx > 0 {
                sub_row = sub_row.push(
                    text(", ")
                        .size(15.0)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.82))
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                );
            }
            if let Some(target) = artist.browse.as_ref() {
                sub_row = sub_row.push(
                    button(
                        text(artist.text.as_str())
                            .size(15.0)
                            .font(FONT_MEDIUM)
                            .shaping(text::Shaping::Auto)
                            .wrapping(text::Wrapping::None),
                    )
                    .padding([1.0_f32, 0.0_f32])
                    .style(lead_artist_link_style)
                    .on_press(UiMessage::OpenBrowse(target.clone())),
                );
            } else {
                sub_row = sub_row.push(
                    text(artist.text.as_str())
                        .size(15.0)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.90))
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                );
            }
        }
    }

    let subtitle_box = container(sub_row.wrap().vertical_spacing(2.0))
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        });

    // Actions row: white primary Play/Shuffle pill + translucent dark-glass More pill
    let context: Arc<[Item]> = [lead.clone()].into();
    let play_action = play_action_for_item(lead, &context, None, is_current);
    let menu_msg = UiMessage::OpenItemContextMenu {
        item: lead.clone(),
        anchor_x: 0.0,
        anchor_y: 0.0,
    };

    let mut actions = Row::new().spacing(8.0).align_y(Vertical::Center);

    if let Some(play_msg) = play_action {
        let is_shuffle_only = lead.play.is_none()
            && lead.video_id.is_none()
            && lead.playlist_id.is_none()
            && lead.shuffle.is_some();

        let primary_content: Element<'a, UiMessage> = if is_current && is_playing {
            row![
                icons::PAUSE.fill().at(15.0, Color::BLACK),
                text("Pause")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Vertical::Center)
            .into()
        } else if is_shuffle_only {
            row![
                icons::SHUFFLE.bold().at(15.0, Color::BLACK),
                text("Shuffle")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Vertical::Center)
            .into()
        } else {
            row![
                icons::PLAY.fill().at(15.0, Color::BLACK),
                text("Play")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Vertical::Center)
            .into()
        };

        let primary_btn = button(container(primary_content).center_y(Length::Fill))
            .height(Length::Fixed(38.0))
            .padding(Padding::from([0.0_f32, 18.0_f32]))
            .style(lead_primary_button_style)
            .on_press(play_msg);

        actions = actions.push(primary_btn);
    }

    let more_btn = button(
        container(
            text("More")
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .center_y(Length::Fill),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .style(lead_secondary_button_style)
    .on_press(menu_msg.clone());

    actions = actions.push(more_btn);

    let actions_box = container(actions).padding(Padding {
        top: 18.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    let inner = Column::new()
        .spacing(0.0)
        .width(Length::Fill)
        .push(art)
        .push(space().height(Length::Fill))
        .push(title_el)
        .push(subtitle_box)
        .push(actions_box);
    // The padding, the picture, the kind of result and the buttons, with what is between them
    let others = 48.0 + 150.0 + 28.0 + (8.0 + 21.0) + (18.0 + 38.0);
    let height = Length::Fixed((others + title_height).max(beside));

    let open_msg = open_message_for_item(lead, &context, None, is_current);
    let hint = open_msg.hint();

    let mut layers = stack![container(inner).padding(24.0).height(height)]
        .width(Length::Fill)
        .height(height);
    let light = best_thumbnail(&lead.thumbs, 300)
        .and_then(|sleeve| state.images.get(&Made::LeadLight.of(sleeve)));
    if let Some(light) = light {
        layers = layers.push_under(
            image(light.clone())
                .content_fit(ContentFit::Fill)
                .width(Length::Fill)
                .height(Length::Fill)
                .border_radius(18.0),
        );
    }
    let card_btn = button(layers)
        .width(Length::Fill)
        .height(height)
        .padding(0.0)
        .style(lead_spotlight_card_style(dark))
        .on_press(open_msg);

    ahead(mouse_area(card_btn).on_right_press(menu_msg), hint)
}

fn lead_spotlight_card_style(dark: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let tint_chroma = if dark.seed.is_vivid() {
        dark.seed.ground.c.clamp(0.06, 0.12)
    } else {
        (dark.seed.ground.c * 0.9).clamp(0.025, 0.055)
    };
    let hue = dark.seed.ground.h;
    let angle = Radians(160.0_f32.to_radians());

    let rest_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.29, tint_chroma, hue, 1.0))
        .add_stop(0.55, oklch_to_color(0.19, tint_chroma * 0.65, hue, 1.0))
        .add_stop(1.0, Color::from_rgb8(0x14, 0x12, 0x13));

    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.33, tint_chroma * 1.08, hue, 1.0))
        .add_stop(0.55, oklch_to_color(0.22, tint_chroma * 0.72, hue, 1.0))
        .add_stop(1.0, Color::from_rgb8(0x19, 0x16, 0x17));

    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.36),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 28.0,
    };

    move |_theme, status| {
        let border = Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
            width: 1.0,
            radius: 18.0.into(),
        };
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => hover_grad,
            _ => rest_grad,
        };
        button::Style {
            background: Some(Background::Gradient(Gradient::Linear(bg))),
            text_color: Color::WHITE,
            border,
            shadow,
            ..button::Style::default()
        }
    }
}

fn lead_primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Active => Color::WHITE,
        button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.88),
        button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.78),
        button::Status::Disabled => Color::from_rgba(1.0, 1.0, 1.0, 0.40),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::BLACK,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        },
        ..button::Style::default()
    }
}

fn lead_secondary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Active => Color::from_rgba(1.0, 1.0, 1.0, 0.16),
        button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.26),
        button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.34),
        button::Status::Disabled => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        },
        ..button::Style::default()
    }
}

fn lead_artist_link_style(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => Color::WHITE,
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.88),
        },
        border: Border::default(),
        ..button::Style::default()
    }
}

fn search_kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Song => "Song",
        ItemKind::Video => "Video",
        ItemKind::Episode => "Episode",
        ItemKind::Album => "Album",
        ItemKind::Playlist => "Playlist",
        ItemKind::Artist => "Artist",
        ItemKind::Podcast => "Podcast",
        ItemKind::Mood => "Mood",
        ItemKind::Other => "Result",
    }
}

fn build_best_songs_block<'a>(
    state: &'a UiState,
    songs: &[&'a Item],
    song_chip: Option<&'a Chip>,
    width: f32,
    p: Palette,
) -> Element<'a, UiMessage> {
    let on_more = song_chip.map(|chip| UiMessage::SelectChip(chip.browse.clone()));
    let heading = container(shelf_header("Songs", None, Some("Show all"), on_more, p))
        .height(Length::Fixed(BEST_HEADING_HEIGHT))
        .align_y(Vertical::Center);
    let shown = &songs[..songs.len().min(MAX_BEST_SONGS)];
    let table = render_search_track_table(state, shown, width);

    Column::new()
        .spacing(6.0)
        .width(Length::Fill)
        .push(heading)
        .push(table)
        .into()
}

// ---------------------------------------------------------------------------
// Filtered Search Results (`SearchView.vue` lines 88-93 & 134-149)
// ---------------------------------------------------------------------------

fn render_filtered_results<'a>(
    state: &'a UiState,
    page: &'a Page,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut seen: HashSet<&'a str> = HashSet::new();
    let mut items: Vec<&'a Item> = Vec::new();
    for section in &page.sections {
        if section.layout == SectionLayout::Message {
            continue;
        }
        for item in &section.items {
            if seen.insert(item.key.as_str()) {
                items.push(item);
            }
        }
    }

    if items.is_empty() {
        return space().height(Length::Fixed(0.0)).into();
    }

    let all_tracks = items.iter().all(|item| {
        matches!(
            item.kind,
            ItemKind::Song | ItemKind::Video | ItemKind::Episode
        )
    });

    if all_tracks {
        render_search_track_table(state, &items, inner_pane_width(state))
    } else {
        let wide = is_wide_video_item_refs(&items);
        render_cards_grid_refs(state, &items, wide, p)
    }
}

fn render_search_track_table<'a>(
    state: &'a UiState,
    items: &[&'a Item],
    width: f32,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let config = TrackTableConfig::fitting(items.iter().copied(), width + ROW_REACH * 2.0);

    let context_items: Arc<[Item]> = items
        .iter()
        .filter(|i| !i.unavailable && (i.kind.is_playable_track() || i.video_id.is_some()))
        .map(|i| (*i).clone())
        .collect();

    want_covers(items.iter().copied(), config, &state.images);
    let items = items.to_vec();
    let rows = track_rows(items.len(), &state.images, move |place| {
        let item = items[place];
        let vid = item_video_id(item);
        let is_current = vid.is_some_and(|id| state.is_track_current(id));
        let is_downloaded = vid.is_some_and(|id| state.is_track_downloaded(id));
        let download_progress = vid.and_then(|id| state.track_download_progress(id));
        let fallback_like = item.like_status.unwrap_or(LikeStatus::Unknown);
        let effective_like = vid
            .map(|id| state.effective_like(id, fallback_like))
            .unwrap_or(fallback_like);

        let row_state = TrackRowState {
            is_current,
            is_playing: is_current && state.is_playing(),
            is_downloaded,
            is_downloading: download_progress.is_some(),
            download_progress,
            is_liked: effective_like == LikeStatus::Like,
            is_selected: false,
        };
        let opts = row_state.into_options(place + 1, config);

        let like = vid.filter(|_| !item.unavailable).map(|id| {
            let next = if effective_like == LikeStatus::Like {
                LikeStatus::Indifferent
            } else {
                LikeStatus::Like
            };
            UiMessage::ToggleLikeVideo(id.to_owned(), next)
        });
        let context_items = Arc::clone(&context_items);
        let open = Rc::new(|target: &BrowseTarget| UiMessage::OpenBrowse(target.clone()));
        track_row(
            item,
            opts,
            &state.images,
            palette,
            TrackRowActions {
                play: Box::new(move || {
                    if is_current {
                        UiMessage::TogglePlayPause
                    } else {
                        UiMessage::PlayItem {
                            item: item.clone(),
                            context_items: Arc::clone(&context_items),
                            playlist_id: item.playlist_id.clone(),
                        }
                    }
                }),
                like,
                artist: open.clone(),
                album: open,
                menu: Rc::new(|| UiMessage::OpenItemContextMenu {
                    item: item.clone(),
                    anchor_x: 0.0,
                    anchor_y: 0.0,
                }),
            },
        )
    });

    reach_out(rows)
}

fn render_message_sections<'a>(messages: &[&'a Section], p: Palette) -> Element<'a, UiMessage> {
    let mut col = Column::new().spacing(12.0).width(Length::Fill);

    for &section in messages {
        let Some(body) = section
            .text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let copy = Column::new().spacing(4.0).width(Length::Fill);
        let copy = if let Some(title) = section
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            copy.push(
                text(title)
                    .size(16.0)
                    .font(FONT_BOLD)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto),
            )
            .push(
                text(body)
                    .size(14.0)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
        } else {
            copy.push(
                text(body)
                    .size(14.5)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
        };

        if let Some(target) = section.more.as_ref() {
            let btn = button(
                row![copy, icons::CARET_RIGHT.at(16.0, p.accent)]
                    .spacing(12.0)
                    .align_y(Vertical::Center)
                    .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(Padding::from([12.0_f32, 16.0_f32]))
            .style(theme::secondary_button_style(p))
            .on_press(UiMessage::OpenBrowse(target.clone()));
            col = col.push(btn);
        } else {
            col = col.push(copy);
        }
    }

    col.into()
}

fn nothing_found_block<'a>(query: &'a str, p: Palette) -> Element<'a, UiMessage> {
    container(
        Column::new()
            .spacing(8.0)
            .width(Length::Fill)
            .push(
                text(format!("Nothing found for “{query}”"))
                    .size(25.0)
                    .font(FONT_HEADING)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .push(
                text("Check the spelling, or search for fewer words.")
                    .size(14.5)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto),
            ),
    )
    .width(Length::Fill)
    .padding(Padding::from([72.0_f32, 0.0_f32]))
    .into()
}

// ---------------------------------------------------------------------------
// Recent Search History, Offline Banners, Loading & Footer Helpers
// ---------------------------------------------------------------------------

fn recent_history_section<'a>(history: &[&'a str], p: Palette) -> Element<'a, UiMessage> {
    let title_row = row![
        icons::CLOCK_COUNTER_CLOCKWISE.at(14.0, p.ink3),
        text("Recent searches")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
        space().width(Length::Fill),
        button(
            row![
                icons::TRASH.at(13.0, p.ink3),
                text("Clear")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([5.0_f32, 10.0_f32]))
        .style(theme::ghost_button_style(p))
        .on_press(UiMessage::SearchClearHistory),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut chips_row: Row<'a, UiMessage> = Row::with_capacity(history.len())
        .spacing(8.0)
        .width(Length::Fill);

    for &term in history {
        chips_row = chips_row.push(history_chip(term, p));
    }

    let wrapped_chips: Element<'a, UiMessage> = chips_row.wrap().vertical_spacing(8.0).into();

    Column::new()
        .spacing(12.0)
        .width(Length::Fill)
        .push(title_row)
        .push(wrapped_chips)
        .into()
}

fn history_chip<'a>(term: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let display_label = truncate_chip_label(term, MAX_HISTORY_CHIP_CHARS);

    let pick_btn = button(
        row![
            icons::CLOCK_COUNTER_CLOCKWISE.at(12.5, p.ink3),
            text(display_label)
                .size(13.5)
                .font(FONT_MEDIUM)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 7.0,
        right: 6.0,
        bottom: 7.0,
        left: 13.0,
    })
    .style(history_pick_button_style(p))
    .on_press(UiMessage::SearchPickSuggestion(term.to_owned()));

    let remove_btn = button(icons::X.at(12.0, p.ink3))
        .padding(Padding::from([6.0_f32, 8.0_f32]))
        .style(history_remove_button_style(p))
        .on_press(UiMessage::SearchRemoveHistory(term.to_owned()));

    let chip_bg = p.ink.scale_alpha(if p.dark { 0.09 } else { 0.07 });

    container(
        row![pick_btn, remove_btn]
            .spacing(2.0)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 4.0,
        bottom: 0.0,
        left: 0.0,
    })
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(chip_bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn history_pick_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(if p.dark { 0.12 } else { 0.09 });
    let press_bg = p.ink.scale_alpha(if p.dark { 0.18 } else { 0.14 });

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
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

fn history_remove_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if p.dark { 0.12 } else { 0.09 };
    let press_alpha = if p.dark { 0.18 } else { 0.14 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink3,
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
                background: Some(Background::Color(p.ink.scale_alpha(press_alpha))),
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

fn offline_full_banner<'a>(p: Palette) -> Element<'a, UiMessage> {
    let icon_badge = container(icons::CLOUD_SLASH.at(22.0, p.accent))
        .center_x(Length::Fixed(48.0))
        .center_y(Length::Fixed(48.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
                0.09
            } else {
                0.07
            }))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 24.0.into(),
            },
            ..container::Style::default()
        });

    let copy = Column::new()
        .spacing(4.0)
        .width(Length::Fill)
        .push(
            text("You're offline")
                .size(16.0)
                .font(FONT_BOLD)
                .line_height(1.2_f32)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
        )
        .push(
            text("Search requires an internet connection. Open Downloads to play your saved music offline.")
                .size(13.5)
                .line_height(1.4_f32)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );

    let downloads_btn = button(
        row![
            icons::DOWNLOAD_SIMPLE.at(15.0, p.well),
            text("Open Downloads")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([9.0_f32, 18.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let go_online_btn = button(
        text("Go online")
            .size(13.5)
            .font(FONT_MEDIUM)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([9.0_f32, 15.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::ToggleOfflineMode(false));

    let actions = row![go_online_btn, downloads_btn]
        .spacing(10.0)
        .align_y(Alignment::Center);

    let banner_row = row![icon_badge, copy, actions]
        .spacing(16.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    container(banner_row)
        .width(Length::Fill)
        .padding(Padding::from([18.0_f32, 20.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 14.0))
        .into()
}

fn offline_compact_banner<'a>(message: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let downloads_btn = button(
        row![
            icons::DOWNLOAD_SIMPLE.at(13.5, p.ink),
            text("Open Downloads")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([6.0_f32, 13.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Downloads {
        collection_id: None,
    }));

    let strip = row![
        icons::CLOUD_SLASH.at(15.0, p.ink2),
        text(message)
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        downloads_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    container(strip)
        .width(Length::Fill)
        .padding(Padding::from([11.0_f32, 15.0_f32]))
        .style(move |_theme: &Theme| subtle_strip_style(p, 14.0))
        .into()
}

fn inline_error_banner<'a>(error: &'a str, p: Palette) -> Element<'a, UiMessage> {
    let retry_btn = button(
        row![
            icons::ARROW_CLOCKWISE.bold().at(13.0, p.ink),
            text("Retry")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(5.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([6.0_f32, 12.0_f32]))
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::RefreshPage);

    let strip = row![
        icons::WARNING_CIRCLE.fill().at(15.0, p.danger),
        text(error)
            .size(13.0)
            .color(p.ink)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        retry_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    container(strip)
        .width(Length::Fill)
        .padding(Padding::from([11.0_f32, 15.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.raise.scale_alpha(0.72))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn subtle_strip_style(p: Palette, radius: f32) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
            0.07
        } else {
            0.06
        }))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
}

fn retry_button<'a>(p: Palette) -> Element<'a, UiMessage> {
    button(
        row![
            icons::ARROW_CLOCKWISE.bold().at(14.0, p.well),
            text("Try again")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([9.0_f32, 20.0_f32]))
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::RefreshPage)
    .into()
}

fn search_loading_skeleton<'a>(p: Palette) -> Element<'a, UiMessage> {
    Column::new()
        .spacing(28.0)
        .width(Length::Fill)
        .push(skeleton_rows(4, p))
        .push(skeleton_cards(4, p))
        .into()
}

fn load_more_footer<'a>(loading: bool, offline: bool, p: Palette) -> Element<'a, UiMessage> {
    let label_content: Element<'a, UiMessage> = if loading {
        text("Loading more…")
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None)
            .into()
    } else {
        row![
            text("Load more")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
            icons::CARET_DOWN.at(14.0, if offline { p.ink3 } else { p.ink2 }),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center)
        .into()
    };

    let btn = button(label_content)
        .padding(Padding::from([10.0_f32, 24.0_f32]))
        .style(theme::secondary_button_style(p))
        .on_press_maybe((!loading && !offline).then_some(UiMessage::LoadMorePage));

    container(btn)
        .width(Length::Fill)
        .align_x(alignment::Horizontal::Center)
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        })
        .into()
}

fn truncate_chip_label(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{Link, Thumbnail, WatchEndpoint};

    fn sample_item(key: &str, kind: ItemKind, title: &str) -> Item {
        Item {
            key: key.to_owned(),
            kind,
            title: title.to_owned(),
            artists: vec![Link {
                text: "Daft Punk".to_owned(),
                browse: Some(BrowseTarget {
                    id: "UC_daft".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Discovery".to_owned(),
                browse: Some(BrowseTarget {
                    id: "MPREb_disc".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
            }),
            details: Vec::new(),
            thumbs: vec![Thumbnail {
                url: "https://example.invalid/art.jpg".to_owned(),
                width: if kind == ItemKind::Video { 320 } else { 226 },
                height: if kind == ItemKind::Video { 180 } else { 226 },
            }],
            duration: (kind == ItemKind::Song).then(|| "3:44".to_owned()),
            plays: (kind == ItemKind::Song).then(|| "120M plays".to_owned()),
            explicit: false,
            unavailable: false,
            video_id: (kind == ItemKind::Song || kind == ItemKind::Video)
                .then(|| format!("vid_{key}")),
            playlist_id: (kind == ItemKind::Playlist).then(|| format!("PL_{key}")),
            set_video_id: None,
            play: Some(WatchEndpoint {
                video_id: (kind == ItemKind::Song).then(|| format!("vid_{key}")),
                playlist_id: (kind == ItemKind::Playlist).then(|| format!("PL_{key}")),
                params: None,
                index: None,
            }),
            shuffle: (kind == ItemKind::Artist).then(|| WatchEndpoint {
                video_id: None,
                playlist_id: Some("OLAK5uy_daft".to_owned()),
                params: None,
                index: None,
            }),
            radio: None,
            browse: Some(BrowseTarget {
                id: format!("id_{key}"),
                params: None,
                kind: Some(kind),
            }),
            like_status: None,
            in_library: None,
            library_tokens: None,
            colour: None,
        }
    }

    #[test]
    fn truncate_chip_label_respects_unicode_char_bounds() {
        assert_eq!(truncate_chip_label("  daft punk  ", 42), "daft punk");
        assert_eq!(truncate_chip_label("東京事変", 4), "東京事変");
        assert_eq!(truncate_chip_label("東京事変バンド", 5), "東京事変…");
    }

    #[test]
    fn search_view_builds_empty_history_and_offline_states() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            state.search.history = vec!["Daft Punk".to_owned(), "Boards of Canada".to_owned()];

            drop(search_view(&state, ""));
            drop(search_view(&state, "   "));

            state.config.downloads.offline_mode = true;
            drop(search_view(&state, ""));
            drop(search_view(&state, "Daft Punk"));

            state.config.downloads.offline_mode = false;
            state.page_loading = true;
            drop(search_view(&state, "Daft Punk"));

            state.page_loading = false;
            state.page_error = Some("Network unreachable".to_owned());
            drop(search_view(&state, "Daft Punk"));
        }
    }

    #[test]
    fn search_view_groups_everything_and_filtered_results() {
        let chips = ["Songs", "Albums", "Artists", "Videos", "Playlists"]
            .into_iter()
            .map(|label| Chip {
                text: label.to_owned(),
                selected: false,
                browse: BrowseTarget {
                    id: "Daft Punk".to_owned(),
                    params: Some(label.to_lowercase()),
                    kind: None,
                },
            })
            .collect();

        let page = Page {
            header: None,
            chips,
            sections: vec![
                Section {
                    key: "top".to_owned(),
                    title: Some("Top result".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Feature,
                    items: vec![
                        sample_item("top_artist", ItemKind::Artist, "Daft Punk"),
                        sample_item("s1", ItemKind::Song, "One More Time"),
                    ],
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "songs".to_owned(),
                    title: Some("Songs".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Tracks,
                    items: vec![
                        sample_item("s2", ItemKind::Song, "Digital Love"),
                        sample_item("s3", ItemKind::Song, "Harder, Better, Faster, Stronger"),
                    ],
                    more: None,
                    continuation: None,
                },
                Section {
                    key: "mixed".to_owned(),
                    title: Some("More".to_owned()),
                    strapline: None,
                    text: None,
                    layout: SectionLayout::Cards,
                    items: vec![
                        sample_item("al1", ItemKind::Album, "Discovery"),
                        sample_item("v1", ItemKind::Video, "Around the World"),
                        sample_item("pl1", ItemKind::Playlist, "French House Classics"),
                        sample_item("pod1", ItemKind::Podcast, "Electronic Stories"),
                    ],
                    more: None,
                    continuation: None,
                },
            ],
            continuation: Some("cont_1".to_owned()),
        };

        let groups = partition_everything(&page);
        assert_eq!(groups.lead.map(|i| i.title.as_str()), Some("Daft Punk"));
        assert_eq!(groups.songs.len(), 3);
        assert_eq!(groups.shelves.len(), 4);
        assert_eq!(groups.shelves[0].title, "Albums");
        assert_eq!(groups.shelves[1].title, "Videos");
        assert_eq!(groups.shelves[2].title, "Playlists");
        assert_eq!(groups.shelves[3].title, "Podcasts and episodes");

        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                route: Route::Search {
                    query: "Daft Punk".to_owned(),
                    params: None,
                },
                current_page: Some(page.clone()),
                ..UiState::default()
            };
            drop(search_view(&state, "Daft Punk"));

            // Narrow viewport stack
            state.viewport_w = 720.0;
            drop(search_view(&state, "Daft Punk"));

            // Filtered songs mode
            state.viewport_w = 1380.0;
            state.route = Route::Search {
                query: "Daft Punk".to_owned(),
                params: Some("songs".to_owned()),
            };
            drop(search_view(&state, "Daft Punk"));
        }
    }
}

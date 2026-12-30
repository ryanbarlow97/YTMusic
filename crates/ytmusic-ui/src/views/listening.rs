//! Listening Stats view (`views/listening.rs`) for `ytmusic-ui`.
//!
//! Displays listening activity across selectable date ranges with an inline
//! podcast filter toggle, summary stat cards, an interactive bar chart,
//! playable Top Tracks, navigable Top Artists, and a hover-styled Top Albums
//! card grid.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Stack, button, column, container, row, scrollable, space, stack, text,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Theme, border, font,
};
use ytmusic_core::{RankedItem, StatsRange, WatchEndpoint, duration_text};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::canvas::bar_chart;
use crate::widgets::cards::{card_grid, section_header};
use crate::widgets::controls::toggle_switch;
use crate::widgets::media::{cover, empty_state, playing_bars, skeleton_rows};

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

const STATS_RANGES: [(StatsRange, &str); 4] = [
    (StatsRange::Week, "Week"),
    (StatsRange::Month, "Month"),
    (StatsRange::Year, "Year"),
    (StatsRange::All, "All"),
];

/// Renders the Listening Stats view.
pub fn listening_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let p = state.palette;
    let summary = &state.listening.summary;

    let header = header_bar(state, p);

    let body: Element<'a, UiMessage> =
        if state.listening.loading && !summary.has_any_plays && summary.total_plays == 0 {
            skeleton_rows(5, p)
        } else if !summary.has_any_plays {
            container(empty_state(
                icons::chart(28.0, p.ink3),
                "No listening history yet",
                "Songs you play for at least 20 seconds will appear here.",
                None,
                p,
            ))
            .width(Length::Fill)
            .height(Length::Fixed(380.0))
            .into()
        } else if summary.total_plays == 0 {
            container(empty_state(
                icons::clock(28.0, p.ink3),
                range_empty_title(state.listening.range),
                "Try a wider date range or include podcasts.",
                None,
                p,
            ))
            .width(Length::Fill)
            .height(Length::Fixed(380.0))
            .into()
        } else {
            let mut sections: Column<'a, UiMessage> = Column::new()
                .spacing(24.0)
                .width(Length::Fill)
                .push(summary_cards_row(state, p))
                .push(activity_chart_card(state, p));

            let has_tracks = !summary.top_tracks.is_empty();
            let has_artists = !summary.top_artists.is_empty();

            if has_tracks && has_artists && state.viewport_w >= 980.0 {
                let dual_row = row![
                    container(top_tracks_card(state, p)).width(Length::FillPortion(1)),
                    container(top_artists_card(state, p)).width(Length::FillPortion(1)),
                ]
                .spacing(20.0)
                .align_y(Vertical::Top)
                .width(Length::Fill);
                sections = sections.push(dual_row);
            } else {
                if has_tracks {
                    sections = sections.push(top_tracks_card(state, p));
                }
                if has_artists {
                    sections = sections.push(top_artists_card(state, p));
                }
            }

            if !summary.top_albums.is_empty() {
                sections = sections.push(top_albums_section(state, p));
            }

            sections.into()
        };

    let page = Column::new()
        .spacing(22.0)
        .width(Length::Fill)
        .max_width(1180.0)
        .push(header)
        .push(body);

    let padded = container(page).width(Length::Fill).padding(Padding {
        top: 28.0,
        right: 32.0,
        bottom: 48.0,
        left: 32.0,
    });

    scrollable(padded)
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

// ---------------------------------------------------------------------------
// Header Bar (Heading + Range Pills + Podcast Filter Toggle)
// ---------------------------------------------------------------------------

fn header_bar<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut heading_row = Row::new().spacing(12.0).align_y(Alignment::Center).push(
        text("Listening")
            .size(28.0)
            .font(FONT_BOLD)
            .line_height(1.15)
            .color(p.ink)
            .shaping(text::Shaping::Auto),
    );

    if state.listening.loading {
        heading_row = heading_row.push(
            text("Updating…")
                .size(12.5)
                .color(p.ink3)
                .wrapping(text::Wrapping::None),
        );
    }

    let mut range_pills = Row::new().spacing(6.0).align_y(Alignment::Center);
    for (range, label) in STATS_RANGES {
        let active = state.listening.range == range;
        let pill = button(
            text(label)
                .size(13.0)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .wrapping(text::Wrapping::None),
        )
        .padding([7.0, 14.0])
        .style(theme::pill_button_style(p, active))
        .on_press(UiMessage::ListeningSetRange(range));
        range_pills = range_pills.push(pill);
    }

    let podcast_toggle = container(
        row![
            text("Include podcasts")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(p.ink2)
                .wrapping(text::Wrapping::None),
            toggle_switch(
                state.listening.include_podcasts,
                false,
                p,
                UiMessage::ListeningToggleIncludePodcasts,
            ),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([5.0, 12.0]))
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    if state.viewport_w >= 860.0 {
        let controls = row![range_pills, podcast_toggle]
            .spacing(14.0)
            .align_y(Alignment::Center);

        row![heading_row, space::horizontal(), controls]
            .spacing(16.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    } else {
        let controls = row![range_pills, podcast_toggle]
            .spacing(14.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(10.0);

        column![heading_row, controls]
            .spacing(14.0)
            .width(Length::Fill)
            .into()
    }
}

// ---------------------------------------------------------------------------
// 4 Summary Glass Cards
// ---------------------------------------------------------------------------

fn summary_cards_row<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let summary = &state.listening.summary;
    let time_val = duration_text(summary.total_seconds);
    let plays_val = format_count(summary.total_plays);
    let tracks_val = format_count(summary.unique_tracks as u64);
    let artists_val = format_count(summary.unique_artists as u64);

    let c1 = stat_card(
        "Time listened",
        time_val,
        icons::clock(16.0, p.accent).into(),
        p,
    );
    let c2 = stat_card("Plays", plays_val, icons::play(15.0, p.accent).into(), p);
    let c3 = stat_card("Tracks", tracks_val, icons::music(16.0, p.accent).into(), p);
    let c4 = stat_card(
        "Artists",
        artists_val,
        icons::user(16.0, p.accent).into(),
        p,
    );

    if state.viewport_w >= 720.0 {
        row![c1, c2, c3, c4]
            .spacing(14.0)
            .width(Length::Fill)
            .into()
    } else {
        column![
            row![c1, c2].spacing(14.0).width(Length::Fill),
            row![c3, c4].spacing(14.0).width(Length::Fill),
        ]
        .spacing(14.0)
        .width(Length::Fill)
        .into()
    }
}

fn stat_card<'a>(
    label: &'static str,
    value: String,
    icon: Element<'a, UiMessage>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let header = row![
        text(label)
            .size(12.5)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
        space::horizontal(),
        container(icon)
            .width(Length::Fixed(30.0))
            .height(Length::Fixed(30.0))
            .center(Length::Fixed(30.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                    0.14
                } else {
                    0.11
                }))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 999.0.into(),
                },
                ..container::Style::default()
            }),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let metric_size = if value.chars().count() >= 9 {
        20.0
    } else {
        23.0
    };
    let metric = text(value)
        .size(metric_size)
        .font(FONT_BOLD)
        .line_height(1.15)
        .color(p.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    container(column![header, metric].spacing(10.0).width(Length::Fill))
        .width(Length::FillPortion(1))
        .padding([14.0, 16.0])
        .style(move |_theme: &Theme| theme::glass_card_style(p, 14.0))
        .into()
}

// ---------------------------------------------------------------------------
// Interactive Bar Chart Card
// ---------------------------------------------------------------------------

fn activity_chart_card<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let range_badge = container(
        text(state.listening.range.label())
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
    )
    .padding([4.0, 10.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.raise)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let top = row![
        text("Activity").size(16.0).font(FONT_BOLD).color(p.ink),
        space::horizontal(),
        range_badge,
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let chart = bar_chart(&state.listening.summary.bars, p, 220.0);

    container(column![top, chart].spacing(12.0).width(Length::Fill))
        .width(Length::Fill)
        .padding([18.0, 20.0])
        .style(move |_theme: &Theme| surface_card_style(p, 16.0))
        .into()
}

// ---------------------------------------------------------------------------
// Top Tracks (1..=10, Clickable Play)
// ---------------------------------------------------------------------------

fn top_tracks_card<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut rows: Column<'a, UiMessage> = Column::new().spacing(4.0).width(Length::Fill);

    for (idx, item) in state
        .listening
        .summary
        .top_tracks
        .iter()
        .take(10)
        .enumerate()
    {
        rows = rows.push(top_track_row(idx + 1, item, state, p));
    }

    let heading = section_header(None, "Top tracks", None, None, p);

    container(column![heading, rows].spacing(14.0).width(Length::Fill))
        .width(Length::Fill)
        .padding([18.0, 18.0])
        .style(move |_theme: &Theme| surface_card_style(p, 16.0))
        .into()
}

fn top_track_row<'a>(
    rank: usize,
    item: &'a RankedItem,
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    let video_id = item
        .video_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| (!item.key.is_empty()).then_some(item.key.as_str()));
    let is_current = video_id.is_some_and(|id| state.is_track_current(id));
    let is_playing = is_current && state.is_playing();

    let rank_slot: Element<'a, UiMessage> = if is_current {
        playing_bars(state.anim_time, is_playing, p.accent, 14.0)
    } else {
        text(rank.to_string())
            .size(12.5)
            .font(Font::MONOSPACE)
            .color(p.ink3)
            .wrapping(text::Wrapping::None)
            .into()
    };

    let rank_box = container(rank_slot)
        .width(Length::Fixed(26.0))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center);

    let artwork = cover(item.thumb.as_deref(), 44.0, 8.0, false, &state.images, p);

    let title_color = if is_current { p.accent } else { p.ink };
    let title_el = container(
        text(item.title.as_str())
            .size(14.0)
            .font(if is_current {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let mut meta_col = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .push(title_el);
    if !item.subtitle.trim().is_empty() {
        meta_col = meta_col.push(
            container(
                text(item.subtitle.as_str())
                    .size(12.5)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }

    let plays_col = column![
        text(plays_label(item.plays))
            .size(12.5)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
        text(duration_text(item.seconds))
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(p.ink3)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(2.0)
    .align_x(Horizontal::Right);

    let content = row![rank_box, artwork, meta_col, plays_col]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    let play_msg = video_id.map(|vid| {
        UiMessage::PlayWatchEndpoint(WatchEndpoint {
            video_id: Some(vid.to_owned()),
            playlist_id: None,
            params: None,
            index: None,
        })
    });

    button(content)
        .width(Length::Fill)
        .padding([8.0, 10.0])
        .style(ranked_row_button_style(p, is_current, play_msg.is_some()))
        .on_press_maybe(play_msg)
        .into()
}

// ---------------------------------------------------------------------------
// Top Artists (1..=10, Full-Row Clickable)
// ---------------------------------------------------------------------------

fn top_artists_card<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut rows: Column<'a, UiMessage> = Column::new().spacing(4.0).width(Length::Fill);

    for (idx, item) in state
        .listening
        .summary
        .top_artists
        .iter()
        .take(10)
        .enumerate()
    {
        rows = rows.push(top_artist_row(idx + 1, item, &state.images, p));
    }

    let heading = section_header(None, "Top artists", None, None, p);

    container(column![heading, rows].spacing(14.0).width(Length::Fill))
        .width(Length::Fill)
        .padding([18.0, 18.0])
        .style(move |_theme: &Theme| surface_card_style(p, 16.0))
        .into()
}

fn top_artist_row<'a>(
    rank: usize,
    item: &'a RankedItem,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let clickable = item.browse.is_some();

    let rank_box = container(
        text(rank.to_string())
            .size(12.5)
            .font(Font::MONOSPACE)
            .color(p.ink3)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(26.0))
    .align_x(Horizontal::Center)
    .align_y(Vertical::Center);

    let avatar = cover(item.thumb.as_deref(), 44.0, 22.0, true, images, p);

    let name_el = container(
        text(item.title.as_str())
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let plays_str = plays_label(item.plays);
    let mut meta_col = Column::new().spacing(2.0).width(Length::Fill).push(name_el);
    if !item.subtitle.trim().is_empty() && item.subtitle.trim() != plays_str {
        meta_col = meta_col.push(
            container(
                text(item.subtitle.as_str())
                    .size(12.0)
                    .color(p.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }

    let stats_col = column![
        text(plays_str)
            .size(12.5)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
        text(duration_text(item.seconds))
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(p.ink3)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(2.0)
    .align_x(Horizontal::Right);

    let mut content = row![rank_box, avatar, meta_col, stats_col]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if clickable {
        content = content.push(icons::chevron_right(14.0, p.ink3));
    }

    button(content)
        .width(Length::Fill)
        .padding([8.0, 10.0])
        .style(ranked_row_button_style(p, false, clickable))
        .on_press_maybe(item.browse.clone().map(UiMessage::OpenBrowse))
        .into()
}

// ---------------------------------------------------------------------------
// Top Albums (1..=10, Hover-Styled Card Grid)
// ---------------------------------------------------------------------------

fn top_albums_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let content_w = effective_listening_width(state);
    let cols = album_grid_columns(content_w);
    let art_size = album_card_art_size(content_w, cols);

    let cards: Vec<Element<'a, UiMessage>> = state
        .listening
        .summary
        .top_albums
        .iter()
        .take(10)
        .enumerate()
        .map(|(idx, item)| top_album_card(idx + 1, item, art_size, &state.images, p))
        .collect();

    let heading = section_header(None, "Top albums", None, None, p);
    let grid = card_grid(cards, cols, 16.0);

    column![heading, grid]
        .spacing(14.0)
        .width(Length::Fill)
        .into()
}

fn top_album_card<'a>(
    rank: usize,
    item: &'a RankedItem,
    art_size: f32,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let clickable = item.browse.is_some();

    let artwork = cover(item.thumb.as_deref(), art_size, 10.0, false, images, p);
    let rank_pill = container(
        text(format!("#{rank}"))
            .size(11.0)
            .font(FONT_BOLD)
            .color(Color::WHITE)
            .wrapping(text::Wrapping::None),
    )
    .padding([3.0, 7.0])
    .style(|_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.08, 0.76))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let art_box: Stack<'a, UiMessage> = stack![
        artwork,
        container(rank_pill)
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .align_x(Horizontal::Left)
            .align_y(Vertical::Top)
            .padding(8.0),
    ]
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(art_size));

    let title = container(
        text(item.title.as_str())
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.22)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(20.0))
    .align_y(Vertical::Center)
    .clip(true);

    let artist_line = if item.subtitle.trim().is_empty() {
        plays_label(item.plays)
    } else {
        item.subtitle.clone()
    };

    let subtitle = container(
        text(artist_line)
            .size(12.0)
            .line_height(1.22)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(17.0))
    .align_y(Vertical::Center)
    .clip(true);

    let stats_line = container(
        text(format!(
            "{} · {}",
            plays_label(item.plays),
            duration_text(item.seconds)
        ))
        .size(11.5)
        .color(p.ink3)
        .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(16.0))
    .align_y(Vertical::Center)
    .clip(true);

    let body = column![
        art_box,
        column![title, subtitle, stats_line]
            .spacing(2.0)
            .width(Length::Fixed(art_size)),
    ]
    .spacing(10.0)
    .width(Length::Fixed(art_size));

    button(body)
        .width(Length::Fixed(art_size + 20.0))
        .padding(10.0)
        .style(album_card_button_style(p, clickable))
        .on_press_maybe(item.browse.clone().map(UiMessage::OpenBrowse))
        .into()
}

// ---------------------------------------------------------------------------
// Formatting & Styling Helpers
// ---------------------------------------------------------------------------

fn range_empty_title(range: StatsRange) -> &'static str {
    match range {
        StatsRange::Week => "No listening in last 7 days",
        StatsRange::Month => "No listening in last 30 days",
        StatsRange::Year => "No listening in last 12 months",
        StatsRange::All => "No listening in all time",
    }
}

fn plays_label(plays: u32) -> String {
    if plays == 1 {
        "1 play".to_owned()
    } else {
        format!("{} plays", format_count(u64::from(plays)))
    }
}

fn format_count(value: u64) -> String {
    let raw = value.to_string();
    let len = raw.len();
    if len <= 3 {
        return raw;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn effective_listening_width(state: &UiState) -> f32 {
    let sidebar_w = if state.config.appearance.sidebar_slim || state.viewport_w < 960.0 {
        68.0
    } else {
        state.config.appearance.sidebar_width.clamp(210.0, 320.0)
    };
    let panel_w = if state.config.appearance.panel_open && state.viewport_w >= 880.0 {
        state.config.appearance.panel_width.clamp(290.0, 440.0)
    } else {
        0.0
    };
    (state.viewport_w - sidebar_w - panel_w - 64.0).max(320.0)
}

fn album_grid_columns(content_w: f32) -> usize {
    ((content_w / 192.0).floor() as usize).clamp(2, 5)
}

fn album_card_art_size(content_w: f32, cols: usize) -> f32 {
    let gaps = (cols.saturating_sub(1) as f32) * 16.0;
    let card_w = (content_w - gaps) / (cols.max(1) as f32);
    (card_w - 22.0).clamp(112.0, 176.0).floor()
}

fn surface_card_style(p: Palette, radius: f32) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: border::radius(radius),
        },
        ..container::Style::default()
    }
}

fn ranked_row_button_style(
    p: Palette,
    is_current: bool,
    interactive: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let current_bg = p.accent.scale_alpha(if p.dark { 0.14 } else { 0.10 });
    let hover_bg = p.ink.scale_alpha(if p.dark { 0.08 } else { 0.06 });
    let press_bg = p.ink.scale_alpha(if p.dark { 0.13 } else { 0.10 });

    move |_theme, status| {
        let base_border = Border {
            color: if is_current {
                p.accent.scale_alpha(0.32)
            } else {
                Color::TRANSPARENT
            },
            width: if is_current { 1.0 } else { 0.0 },
            radius: 10.0.into(),
        };

        if !interactive {
            return button::Style {
                background: is_current.then_some(Background::Color(current_bg)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            };
        }

        match status {
            button::Status::Active => button::Style {
                background: is_current.then_some(Background::Color(current_bg)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(if is_current {
                    p.accent.scale_alpha(if p.dark { 0.20 } else { 0.15 })
                } else {
                    hover_bg
                })),
                text_color: p.ink,
                border: Border {
                    color: if is_current {
                        p.accent.scale_alpha(0.45)
                    } else {
                        p.border
                    },
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            },
        }
    }
}

fn album_card_button_style(
    p: Palette,
    interactive: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let base_border = Border {
            color: p.border,
            width: 1.0,
            radius: 14.0.into(),
        };

        if !interactive {
            return button::Style {
                background: Some(Background::Color(p.surface)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            };
        }

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.surface)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.raise)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.raise2)),
                text_color: p.ink,
                border: Border {
                    color: p.accent.scale_alpha(0.48),
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.surface)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{BarPoint, BrowseTarget, ItemKind, ListeningSummary};

    #[test]
    fn helpers_format_counts_and_range_titles() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(1234), "1,234");
        assert_eq!(format_count(1_000_000), "1,000,000");

        assert_eq!(plays_label(1), "1 play");
        assert_eq!(plays_label(5), "5 plays");
        assert_eq!(plays_label(1250), "1,250 plays");

        assert_eq!(
            range_empty_title(StatsRange::Week),
            "No listening in last 7 days"
        );
        assert_eq!(
            range_empty_title(StatsRange::Month),
            "No listening in last 30 days"
        );
        assert_eq!(
            range_empty_title(StatsRange::Year),
            "No listening in last 12 months"
        );
        assert_eq!(
            range_empty_title(StatsRange::All),
            "No listening in all time"
        );
    }

    #[test]
    fn listening_view_builds_for_empty_and_populated_states() {
        let empty = UiState::default();
        let _ = listening_view(&empty);

        let mut range_empty = UiState::default();
        range_empty.listening.summary.has_any_plays = true;
        range_empty.listening.summary.total_plays = 0;
        let _ = listening_view(&range_empty);

        let mut populated = UiState::default();
        populated.listening.include_podcasts = true;
        populated.listening.summary = ListeningSummary {
            total_seconds: 5400,
            total_plays: 24,
            unique_tracks: 12,
            unique_artists: 5,
            has_any_plays: true,
            has_podcasts: true,
            bars: vec![BarPoint {
                key: "2026-12-30".to_owned(),
                label: "Dec 30".to_owned(),
                tooltip: "Wed, Dec 30".to_owned(),
                seconds: 5400,
            }],
            top_tracks: vec![RankedItem {
                key: "vid1".to_owned(),
                title: "Midnight Groove".to_owned(),
                subtitle: "The Quartet".to_owned(),
                thumb: None,
                plays: 5,
                seconds: 1200,
                video_id: Some("vid1".to_owned()),
                browse: None,
                artists: Vec::new(),
                album: None,
            }],
            top_artists: vec![RankedItem {
                key: "art1".to_owned(),
                title: "The Quartet".to_owned(),
                subtitle: "3 tracks".to_owned(),
                thumb: None,
                plays: 8,
                seconds: 2100,
                video_id: None,
                browse: Some(BrowseTarget {
                    id: "UC123".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
                artists: Vec::new(),
                album: None,
            }],
            top_albums: vec![RankedItem {
                key: "alb1".to_owned(),
                title: "Late Sessions".to_owned(),
                subtitle: "The Quartet".to_owned(),
                thumb: None,
                plays: 7,
                seconds: 1800,
                video_id: None,
                browse: Some(BrowseTarget {
                    id: "MPREb_123".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Album),
                }),
                artists: Vec::new(),
                album: None,
            }],
        };
        let _ = listening_view(&populated);
    }
}
